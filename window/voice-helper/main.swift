// bate-voice: the program that listens for the Bate window. `bate-voice record` records a meeting
// (record.swift); with no argument it is the dictation helper.
//
// The window starts it when the person presses the microphone button or the talk key, and closes
// its standard input when they press it again or let the key go. Line protocol:
//   stderr  "bate-voice-ready"  the microphone is open (audio heard from now on is kept)
//   stderr  "bate-voice-partial <words>"  what has been heard so far, on one line, while listening
//   stdout  the transcript, once, after standard input closes
// `bate-voice --language` opens no microphone and asks for nothing: it prints, in English, the
// language that would be heard, or ends with 5.
//   exit    0 done, 3 microphone refused, 4 speech recognition refused,
//           5 no on-device recognizer for this Mac's language, 6 no microphone
// The microphone opens first. Audio heard before a recognizer is ready is kept and handed to it
// when it is, so the first words are not lost. On macOS 26 the newer on-device transcriber is used
// when the language asset is installed; otherwise the on-device speech recognizer.
// `BATE_VOICE_WORDS` in the environment, a JSON list, has the person's own words: the recognizer is
// told to expect them. A list that cannot be read, or that it does not take, stops nothing.

@preconcurrency import AVFoundation
import Foundation
import Speech

/// Audio from the microphone, kept in order until a recognizer takes it, then passed on.
final class Sink {
    private let lock = NSLock()
    private var pending: [AVAudioPCMBuffer] = []
    private var consumer: ((AVAudioPCMBuffer) -> Void)?
    private var onEnd: (() -> Void)?
    private var ended = false

    func push(_ buffer: AVAudioPCMBuffer) {
        lock.lock()
        defer { lock.unlock() }
        if let consumer {
            consumer(buffer)
        } else if let copy = Sink.copy(buffer) {
            pending.append(copy)
        }
    }

    /// Hands over what was heard so far, then everything after it; `onEnd` runs once the audio ends.
    func attach(_ consumer: @escaping (AVAudioPCMBuffer) -> Void, onEnd: @escaping () -> Void) {
        lock.lock()
        defer { lock.unlock() }
        for buffer in pending { consumer(buffer) }
        pending = []
        self.consumer = consumer
        self.onEnd = onEnd
        if ended { onEnd() }
    }

    func finish() {
        lock.lock()
        defer { lock.unlock() }
        ended = true
        onEnd?()
    }

    /// The tap reuses its buffers, so a buffer that waits is copied.
    private static func copy(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        guard let copy = AVAudioPCMBuffer(pcmFormat: buffer.format, frameCapacity: buffer.frameCapacity) else {
            return nil
        }
        copy.frameLength = buffer.frameLength
        let source = UnsafeMutableAudioBufferListPointer(buffer.mutableAudioBufferList)
        let target = UnsafeMutableAudioBufferListPointer(copy.mutableAudioBufferList)
        for (from, to) in zip(source, target) {
            guard let src = from.mData, let dst = to.mData else { continue }
            memcpy(dst, src, Int(min(from.mDataByteSize, to.mDataByteSize)))
        }
        return copy
    }
}

/// What was recognized, and a signal for when no more will come.
final class Heard {
    private let lock = NSLock()
    private var text = ""
    let done = DispatchSemaphore(value: 0)
    private var signaled = false

    func set(_ value: String) {
        lock.lock()
        text = value
        lock.unlock()
        announce()
    }

    func add(_ piece: String) {
        lock.lock()
        text += piece
        lock.unlock()
        announce()
    }

    /// The window shows the words heard so far, dimmed, until the final text comes.
    private func announce() {
        let line = String(value.split(whereSeparator: { $0.isNewline }).joined(separator: " ").suffix(400))
        if !line.isEmpty { say("bate-voice-partial " + line) }
    }

    var value: String {
        lock.lock()
        defer { lock.unlock() }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func finish() {
        lock.lock()
        let first = !signaled
        signaled = true
        lock.unlock()
        if first { done.signal() }
    }
}

func expectedWords() -> [String] {
    let list = ProcessInfo.processInfo.environment["BATE_VOICE_WORDS"] ?? "[]"
    return (try? JSONDecoder().decode([String].self, from: Data(list.utf8))) ?? []
}

func say(_ line: String) {
    FileHandle.standardError.write(Data((line + "\n").utf8))
}

func askMicrophone() -> Bool {
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized: return true
    case .denied, .restricted: return false
    default:
        let answered = DispatchSemaphore(value: 0)
        var granted = false
        AVCaptureDevice.requestAccess(for: .audio) { ok in
            granted = ok
            answered.signal()
        }
        _ = answered.wait(timeout: .now() + 30)
        return granted
    }
}

func askSpeech() -> Bool {
    switch SFSpeechRecognizer.authorizationStatus() {
    case .authorized: return true
    case .denied, .restricted: return false
    default:
        let answered = DispatchSemaphore(value: 0)
        var granted = false
        SFSpeechRecognizer.requestAuthorization { status in
            granted = status == .authorized
            answered.signal()
        }
        _ = answered.wait(timeout: .now() + 30)
        return granted
    }
}

/// The recognizer that has been around since macOS 10.15, on the device only.
func listenWithRecognizer(_ sink: Sink, _ heard: Heard) -> Bool {
    guard let recognizer = SFSpeechRecognizer(), recognizer.isAvailable, recognizer.supportsOnDeviceRecognition else {
        return false
    }
    let request = SFSpeechAudioBufferRecognitionRequest()
    request.requiresOnDeviceRecognition = true
    request.shouldReportPartialResults = true
    // Apple's limit for one request.
    request.contextualStrings = Array(expectedWords().prefix(100))
    _ = recognizer.recognitionTask(with: request) { result, error in
        if let result {
            heard.set(result.bestTranscription.formattedString)
            if result.isFinal { heard.finish() }
        }
        if error != nil { heard.finish() }
    }
    sink.attach({ request.append($0) }, onEnd: { request.endAudio() })
    return true
}

/// The Mac's language as the newer transcriber has it, when its asset is installed.
@available(macOS 26.0, *)
func transcriberLocale() async -> Locale? {
    guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) else {
        return nil
    }
    let installed = await SpeechTranscriber.installedLocales
    return installed.contains { $0.identifier(.bcp47) == locale.identifier(.bcp47) } ? locale : nil
}

/// The language that would be heard now, chosen as listening chooses it.
func language() async -> String? {
    var locale: Locale?
    if #available(macOS 26.0, *) { locale = await transcriberLocale() }
    if locale == nil, let recognizer = SFSpeechRecognizer(), recognizer.supportsOnDeviceRecognition {
        locale = recognizer.locale
    }
    return locale.flatMap { Locale(identifier: "en").localizedString(forIdentifier: $0.identifier) }
}

/// The newer on-device transcriber of macOS 26, when the language asset is installed. False when
/// it cannot be used, before anything has been taken from the sink.
@available(macOS 26.0, *)
func listenWithTranscriber(_ sink: Sink, _ heard: Heard, micFormat: AVAudioFormat) async -> Bool {
    guard let locale = await transcriberLocale() else { return false }
    let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
    guard await AssetInventory.status(forModules: [transcriber]) == .installed,
        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: micFormat)
    else {
        return false
    }
    let converter = micFormat == format ? nil : AVAudioConverter(from: micFormat, to: format)
    if micFormat != format && converter == nil { return false }
    let analyzer = SpeechAnalyzer(modules: [transcriber])
    let context = AnalysisContext()
    context.contextualStrings[.general] = expectedWords()
    try? await analyzer.setContext(context)
    let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
    do {
        try await analyzer.prepareToAnalyze(in: format)
        try await analyzer.start(inputSequence: stream)
    } catch {
        return false
    }

    let results = Task {
        do {
            for try await result in transcriber.results {
                heard.add(String(result.text.characters) + " ")
            }
        } catch {}
    }
    sink.attach(
        { buffer in
            guard let converter else {
                input.yield(AnalyzerInput(buffer: buffer))
                return
            }
            let ratio = format.sampleRate / micFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 1
            guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
            var supplied = false
            var failure: NSError?
            converter.convert(to: out, error: &failure) { _, status in
                if supplied {
                    status.pointee = .noDataNow
                    return nil
                }
                supplied = true
                status.pointee = .haveData
                return buffer
            }
            if failure == nil, out.frameLength > 0 { input.yield(AnalyzerInput(buffer: out)) }
        },
        onEnd: { input.finish() })
    Task {
        try? await analyzer.finalizeAndFinishThroughEndOfInput()
        await results.value
        heard.finish()
    }
    return true
}

if CommandLine.arguments.dropFirst().first == "--language" {
    Task.detached {
        guard let language = await language() else { exit(5) }
        print(language)
        exit(0)
    }
    dispatchMain()
}

if CommandLine.arguments.dropFirst().first == "record" {
    recordMeeting(system: CommandLine.arguments.contains("--system"))
}

guard askMicrophone() else { exit(3) }
guard askSpeech() else { exit(4) }

let engine = AVAudioEngine()
let inputNode = engine.inputNode
let micFormat = inputNode.outputFormat(forBus: 0)
guard micFormat.sampleRate > 0, micFormat.channelCount > 0 else { exit(6) }

let sink = Sink()
let heard = Heard()
inputNode.installTap(onBus: 0, bufferSize: 1024, format: micFormat) { buffer, _ in
    sink.push(buffer)
}
engine.prepare()
do {
    try engine.start()
} catch {
    exit(6)
}
say("bate-voice-ready")

// The recognizer is chosen while the microphone is already listening.
Task.detached {
    if #available(macOS 26.0, *), await listenWithTranscriber(sink, heard, micFormat: micFormat) {
        return
    }
    if !listenWithRecognizer(sink, heard) { exit(5) }
}

// The window closes standard input when the person is done speaking.
while FileHandle.standardInput.availableData.count > 0 {}

engine.stop()
inputNode.removeTap(onBus: 0)
sink.finish()
_ = heard.done.wait(timeout: .now() + 8)

let output = heard.value
if !output.isEmpty { print(output) }
exit(0)
