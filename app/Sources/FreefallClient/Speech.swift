import AVFoundation
import Foundation

/// Spoken replies: every `say` line is queued and spoken in order.
///
/// The default engine is the on-device voice (AVSpeechSynthesizer): no key,
/// no network. The optional cloud voice uses the OpenAI key the app already
/// keeps for the brain. Cloud speech is verified against its transcript before
/// playback. It is off by default and falls back to the on-device voice without a key.
/// `stop()` silences either engine at once (talk shortcut, Esc).
public protocol SpeechEngine: AnyObject {
    var name: String { get }
    /// Queue one line; lines play in order.
    func speak(_ text: String)
    /// Stop now and drop everything queued.
    func stop()
}

/// What the user picked in Settings > Voice.
public struct SpeechSettings: Equatable, Sendable {
    public enum Engine: String, CaseIterable, Sendable {
        case system  // on-device, default
        case openai  // cloud, optional
    }

    /// Spoken replies are opt-in: off unless the user turned them on.
    public var enabled = false
    public var engine: Engine = .system
    /// On-device: an AVSpeechSynthesisVoice identifier (nil = the system
    /// voice for the user's language). Cloud: an OpenAI voice name.
    public var voice: String?
    /// 0...1, 0.5 is normal speed.
    public var rate: Double = 0.5

    public init(enabled: Bool = false, engine: Engine = .system, voice: String? = nil, rate: Double = 0.5) {
        self.enabled = enabled
        self.engine = engine
        self.voice = voice
        self.rate = rate
    }

    public static let cloudVoices = ["alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"]
}

public enum Speech {
    /// The engine for these settings, or nil when voice is off. The cloud
    /// voice needs an OpenAI key; without one the on-device voice speaks.
    public static func make(_ s: SpeechSettings, openAIKey: () -> String?) -> SpeechEngine? {
        guard s.enabled else { return nil }
        let local = SystemSpeech(voice: s.engine == .system ? s.voice : nil, rate: s.rate)
        if s.engine == .openai, let key = openAIKey()?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty {
            let voice = s.voice.flatMap { SpeechSettings.cloudVoices.contains($0) ? $0 : nil } ?? "alloy"
            return OpenAISpeech(key: key, voice: voice, rate: s.rate, fallback: local)
        }
        return local
    }
}

// MARK: - On-device

public final class SystemSpeech: SpeechEngine {
    public let name = "system"
    let synth = AVSpeechSynthesizer()
    let voice: AVSpeechSynthesisVoice?
    let rate: Float

    public init(voice: String? = nil, rate: Double = 0.5) {
        self.voice = voice.flatMap { AVSpeechSynthesisVoice(identifier: $0) }
        // AVSpeechUtterance's own scale: 0...1, default 0.5.
        let lo = Double(AVSpeechUtteranceMinimumSpeechRate), hi = Double(AVSpeechUtteranceMaximumSpeechRate)
        self.rate = Float(lo + (hi - lo) * min(1, max(0, rate)))
    }

    /// The utterance `speak` plays for a line; nil for a blank one.
    public func utterance(_ text: String) -> AVSpeechUtterance? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return nil }
        let u = AVSpeechUtterance(string: t)
        u.voice = voice
        u.rate = rate
        return u
    }

    public func speak(_ text: String) {
        guard let u = utterance(text) else { return }
        synth.speak(u)  // queued after anything still speaking
    }

    public func stop() { synth.stopSpeaking(at: .immediate) }

    /// Installed voices for the Settings picker: (identifier, "Name (language)").
    public static var voices: [(id: String, name: String)] {
        AVSpeechSynthesisVoice.speechVoices()
            .sorted { ($0.language, $0.name) < ($1.language, $1.name) }
            .map { ($0.identifier, "\($0.name) (\($0.language))") }
    }
}

// MARK: - Cloud (OpenAI Realtime)

/// Where streamed PCM16 24 kHz mono audio goes. `VoicePlayer` plays it.
public protocol PCMSink: AnyObject {
    func play(_ pcm: Data)
    func flush()
}

extension VoicePlayer: PCMSink {}

public final class OpenAISpeech: SpeechEngine {
    public let name = "openai"
    /// Legacy HTTP values retained only for the injectable compatibility seam.
    static let endpoint = URL(string: "https://api.openai.com/v1/audio/speech")!
    static let model = "gpt-4o-mini-tts"
    public static let realtimeEndpoint = URL(string: "wss://api.openai.com/v1/realtime")!
    public static let realtimeModel = "gpt-realtime-2.1-mini"
    /// 100 ms of PCM16 at 24 kHz: the first chunk played, and each after it.
    static let chunkBytes = 4_800

    /// Bytes of the response body as they arrive; throws on a non-2xx status.
    typealias Fetch = (URLRequest) -> AsyncThrowingStream<Data, Error>

    let key: String
    let voice: String
    let speed: Double
    let sink: PCMSink
    /// Explicit injection keeps the older fetch-based test seam isolated;
    /// normal app construction uses the Realtime API below.
    let fetch: Fetch?
    let fallback: SpeechEngine?
    /// Plain-words errors (never the key), for the client log.
    public var onError: ((String) -> Void)?

    private let lock = NSLock()
    private var queue: [String] = []
    private var worker: Task<Void, Never>?
    private var generation = 0
    private var activeSocket: URLSessionWebSocketTask?

    public init(key: String, voice: String = "alloy", rate: Double = 0.5, sink: PCMSink = VoicePlayer(),
                fallback: SpeechEngine? = nil, fetch: Fetch? = nil) {
        self.key = key
        self.voice = voice
        // 0.5 -> 1x; 0 -> 0.5x; 1 -> 2x (the API takes 0.25...4).
        self.speed = min(1.5, max(0.25, pow(2, (min(1, max(0, rate)) - 0.5) * 2)))
        self.sink = sink
        self.fallback = fallback
        self.fetch = fetch
    }

    func request(for text: String) -> URLRequest {
        var r = URLRequest(url: Self.endpoint)
        r.httpMethod = "POST"
        r.timeoutInterval = 20
        r.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let body: [String: Any] = ["model": Self.model, "input": text, "voice": voice, "response_format": "pcm",
                                   "speed": (speed * 100).rounded() / 100]
        r.httpBody = try? JSONSerialization.data(withJSONObject: body, options: [.sortedKeys])
        return r
    }

    public func speak(_ text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        lock.lock()
        queue.append(String(t.prefix(4_000)))
        let start = worker == nil
        let gen = generation
        if start { worker = Task { [weak self] in await self?.drain(gen) } }
        lock.unlock()
    }

    public func stop() {
        lock.lock()
        generation += 1
        queue.removeAll()
        worker?.cancel()
        worker = nil
        let socket = activeSocket
        activeSocket = nil
        lock.unlock()
        socket?.cancel(with: .goingAway, reason: nil)
        sink.flush()
        fallback?.stop()
    }

    func next(_ gen: Int) -> String? {
        lock.lock()
        defer { lock.unlock() }
        guard gen == generation, !queue.isEmpty else {
            if gen == generation { worker = nil }
            return nil
        }
        return queue.removeFirst()
    }

    func current(_ gen: Int) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return gen == generation && !Task.isCancelled
    }

    private func register(_ socket: URLSessionWebSocketTask, for gen: Int) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard gen == generation else { return false }
        activeSocket = socket
        return true
    }

    private func clear(_ socket: URLSessionWebSocketTask) {
        lock.lock()
        defer { lock.unlock() }
        if activeSocket === socket { activeSocket = nil }
    }

    /// One line at a time; spoken lines stay queued in order.
    func drain(_ gen: Int) async {
        while let text = next(gen) {
            if let fetch {
                await drainInjectedFetch(text, gen: gen, fetch: fetch)
            } else {
                await drainRealtime(text, gen: gen)
            }
        }
    }

    /// Compatibility seam for existing fetch-injected tests. App settings use
    /// the Realtime WebSocket path; this legacy HTTP endpoint is never selected
    /// by normal construction.
    private func drainInjectedFetch(_ text: String, gen: Int, fetch: @escaping Fetch) async {
            var pending = Data()
            var played = false
            do {
                for try await bytes in fetch(request(for: text)) {
                    guard current(gen) else { return }
                    pending.append(bytes)
                    while pending.count >= Self.chunkBytes {
                        sink.play(pending.prefix(Self.chunkBytes))
                        pending.removeFirst(Self.chunkBytes)
                        played = true
                    }
                }
                guard current(gen) else { return }
                let even = pending.count - pending.count % 2
                if even > 0 { sink.play(pending.prefix(even)); played = true }
            } catch {
                guard current(gen) else { return }
                onError?("cloud voice failed: \(Self.describe(error)); using the on-device voice")
                if !played { fallback?.speak(text) }
            }
    }

    /// Fetch a single spoken reply over Realtime, verify the returned transcript
    /// against the requested words, then queue PCM only after the check passes.
    /// This prevents a paraphrase or failed response from being reported as a
    /// successful spoken reply.
    private func drainRealtime(_ text: String, gen: Int) async {
        do {
            var components = URLComponents(url: Self.realtimeEndpoint, resolvingAgainstBaseURL: false)!
            components.queryItems = [URLQueryItem(name: "model", value: Self.realtimeModel)]
            var request = URLRequest(url: components.url!)
            request.timeoutInterval = 60
            request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
            let socket = URLSession.shared.webSocketTask(with: request)
            guard register(socket, for: gen) else { return }
            defer {
                clear(socket)
                socket.cancel(with: .goingAway, reason: nil)
            }
            socket.resume()

            let realtimeSpeed = min(1.5, max(0.25, speed))
            try await Self.send(["type": "session.update", "session": [
                "type": "realtime",
                "instructions": "Read the user's provided text verbatim. Do not add, omit, or change words.",
                "output_modalities": ["audio"],
                "audio": ["output": [
                    "format": ["type": "audio/pcm", "rate": 24_000],
                    "voice": realtimeVoice,
                    "speed": realtimeSpeed,
                ]],
            ]], over: socket)

            while current(gen) {
                let event = try await Self.receiveJSON(from: socket)
                if event["type"] as? String == "session.updated" { break }
                if event["type"] as? String == "error" {
                    throw Self.realtimeError(event, fallback: "session error")
                }
            }
            guard current(gen) else { return }

            try await Self.send(["type": "conversation.item.create", "item": [
                "type": "message", "role": "user",
                "content": [["type": "input_text", "text": text]],
            ]], over: socket)
            try await Self.send(["type": "response.create", "response": ["output_modalities": ["audio"]]], over: socket)

            var audio = Data()
            var transcriptParts: [String] = []
            var completed = false
            while current(gen), !completed {
                let event = try await Self.receiveJSON(from: socket)
                switch event["type"] as? String {
                case "response.output_audio.delta":
                    guard let encoded = event["delta"] as? String, let chunk = Data(base64Encoded: encoded), chunk.count % 2 == 0 else {
                        throw NSError(domain: "FreefallSpeech", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid PCM audio"])
                    }
                    guard audio.count + chunk.count <= 64 * 1024 * 1024 else {
                        throw NSError(domain: "FreefallSpeech", code: 2, userInfo: [NSLocalizedDescriptionKey: "audio response exceeded the size limit"])
                    }
                    audio.append(chunk)
                case "response.output_audio_transcript.delta":
                    transcriptParts.append(event["delta"] as? String ?? "")
                case "response.output_audio_transcript.done":
                    if let transcript = event["transcript"] as? String, !transcript.isEmpty { transcriptParts = [transcript] }
                case "response.done":
                    let response = event["response"] as? [String: Any] ?? [:]
                    guard response["status"] as? String == "completed" else {
                        throw NSError(domain: "FreefallSpeech", code: 3, userInfo: [NSLocalizedDescriptionKey: "response did not complete"])
                    }
                    completed = true
                case "error":
                    throw Self.realtimeError(event, fallback: "response error")
                default:
                    break
                }
            }
            guard current(gen) else { return }
            let transcript = transcriptParts.joined(separator: " ")
            guard !audio.isEmpty, Self.words(transcript) == Self.words(text), !Self.words(transcript).isEmpty else {
                throw NSError(domain: "FreefallSpeech", code: 4, userInfo: [NSLocalizedDescriptionKey: "speech did not match requested text"])
            }
            for start in stride(from: 0, to: audio.count, by: Self.chunkBytes) {
                guard current(gen) else { return }
                let end = min(audio.count, start + Self.chunkBytes)
                sink.play(audio.subdata(in: start..<end))
            }
        } catch {
            guard current(gen) else { return }
            onError?("cloud voice failed: \(Self.describeRealtime(error)); using the on-device voice")
            fallback?.speak(text)
        }
    }

    private var realtimeVoice: String { SpeechSettings.cloudVoices.contains(voice) ? voice : "alloy" }

    private static func send(_ value: [String: Any], over socket: URLSessionWebSocketTask) async throws {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        guard let json = String(data: data, encoding: .utf8) else {
            throw NSError(domain: "FreefallSpeech", code: 5, userInfo: [NSLocalizedDescriptionKey: "could not encode Realtime event"])
        }
        try await socket.send(.string(json))
    }

    private static func receiveJSON(from socket: URLSessionWebSocketTask) async throws -> [String: Any] {
        let message = try await socket.receive()
        let data: Data
        switch message {
        case .string(let text): data = Data(text.utf8)
        case .data(let bytes): data = bytes
        @unknown default:
            throw NSError(domain: "FreefallSpeech", code: 6, userInfo: [NSLocalizedDescriptionKey: "unsupported Realtime event"])
        }
        guard let value = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw NSError(domain: "FreefallSpeech", code: 7, userInfo: [NSLocalizedDescriptionKey: "invalid Realtime event"])
        }
        return value
    }

    private static func realtimeError(_ event: [String: Any], fallback: String) -> Error {
        let value = event["error"] as? [String: Any] ?? [:]
        let code = value["code"] as? String ?? fallback
        return NSError(domain: "FreefallSpeech", code: 8, userInfo: [NSLocalizedDescriptionKey: code])
    }

    private static func words(_ text: String) -> [String] {
        text.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }

    private static func describeRealtime(_ error: Error) -> String {
        if let url = error as? URLError { return "network error \(url.code.rawValue)" }
        let message = (error as NSError).localizedDescription
        return message.isEmpty ? "Realtime request failed" : String(message.prefix(120))
    }

    enum FetchError: Error, Equatable { case status(Int) }

    static func describe(_ error: Error) -> String {
        if case FetchError.status(let code) = error { return "HTTP \(code)" }
        return (error as? URLError).map { "network error \($0.code.rawValue)" } ?? "error"
    }

    /// URLSession streaming kept for fetch-injected compatibility tests only.
    static func urlSessionFetch(_ request: URLRequest) -> AsyncThrowingStream<Data, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let (bytes, response) = try await URLSession.shared.bytes(for: request)
                    if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
                        throw FetchError.status(http.statusCode)
                    }
                    var buf = Data()
                    buf.reserveCapacity(chunkBytes)
                    for try await b in bytes {
                        buf.append(b)
                        if buf.count >= chunkBytes {
                            continuation.yield(buf)
                            buf = Data()
                            buf.reserveCapacity(chunkBytes)
                        }
                    }
                    if !buf.isEmpty { continuation.yield(buf) }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}
