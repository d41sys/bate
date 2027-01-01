// `bate-voice record [--system]`: a meeting, from the person's press in the window to their Stop.
//
// The window gives the file to write as standard output, so this program opens none, and holds
// standard input open while the recording runs: closed, by Stop or because the window is gone, the
// recording ends. The sound is the microphone and, with `--system` on macOS 14.4 and later, what
// the Mac plays, mixed to one channel. It is written as AAC in ADTS, where every packet (64 ms)
// has a header of its own and nothing is written at the end: the file can be played up to the last
// packet whenever this program, the window or the Mac stops.
//
//   stderr  "bate-voice-ready"               the microphone is open and the recording runs
//   stderr  "bate-voice-time <seconds>"      how long the recording is, once a second
//   stderr  "bate-voice-ending <seconds>"    it stops by itself in so long
//   stderr  "bate-voice-microphone lost|back"  it gives nothing, or for a minute only silence
//   stderr  "bate-voice-system none|silent|heard"  the Mac's sound cannot be had, now; other
//                                            programs play and for some time none of it was heard;
//                                            it is heard (again)
//   stderr  "bate-voice-limit"               it has stopped by itself
//   exit    0 done, 3 microphone refused, 6 no microphone, 7 the file cannot be written

@preconcurrency import AVFoundation
import CoreAudio
import Foundation

/// What the reader of recordings takes (`agentcore/src/recording.rs`, `proto/src/recording.rs`):
/// 4 hours and 200 MiB. The recording stops a little before either.
enum Limit {
    static let seconds = 4 * 3600 - 10
    static let bytes = 199 << 20
    static let warning = 10 * 60
}

/// The sound of the recording: one channel, at the rate the speech models hear.
let recordedRate = 16_000.0

/// A line for the window. It may be gone, which must not end this program before the file is done.
func tell(_ line: String) {
    let bytes = Array((line + "\n").utf8)
    _ = bytes.withUnsafeBytes { Darwin.write(2, $0.baseAddress, $0.count) }
}

/// Sound that comes at a source's own pace, until the recording's clock takes it.
final class Track {
    /// What a source may be ahead by: more is the drift of its clock, or a burst after a stall.
    private static let most = Int(recordedRate)
    private let lock = NSLock()
    private var waiting: [Float] = []
    private var came = DispatchTime.now()
    private var loud = false

    func push(_ samples: [Float]) {
        lock.lock()
        defer { lock.unlock() }
        came = .now()
        loud = loud || samples.contains { $0 != 0 }
        waiting += samples
        if waiting.count > Track.most { waiting.removeFirst(waiting.count - Track.most) }
    }

    /// Adds the next samples to `out`; where there are none it stays as it is.
    func mix(into out: inout [Float]) {
        lock.lock()
        defer { lock.unlock() }
        let count = min(out.count, waiting.count)
        for i in 0..<count { out[i] += waiting[i] }
        waiting.removeFirst(count)
    }

    /// Seconds since the source last gave anything.
    var quiet: Double {
        lock.lock()
        defer { lock.unlock() }
        return Double(DispatchTime.now().uptimeNanoseconds - came.uptimeNanoseconds) / 1e9
    }

    /// Whether anything but silence came since this was last asked.
    func heard() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        defer { loud = false }
        return loud
    }

    /// The recording's clock starts now: what came before it would be late in all that follows.
    func empty() {
        lock.lock()
        defer { lock.unlock() }
        waiting.removeAll()
    }
}

/// Brings a source's buffers to one channel at `recordedRate`.
final class Resampler {
    private let from: AVAudioFormat
    private let to: AVAudioFormat
    private let converter: AVAudioConverter

    init?(rate: Double) {
        guard let from = AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1),
            let to = AVAudioFormat(standardFormatWithSampleRate: recordedRate, channels: 1),
            let converter = AVAudioConverter(from: from, to: to)
        else { return nil }
        (self.from, self.to, self.converter) = (from, to, converter)
    }

    func take(_ buffer: AVAudioPCMBuffer) -> [Float] {
        let frames = Int(buffer.frameLength)
        let channels = Int(buffer.format.channelCount)
        guard frames > 0, channels > 0, let data = buffer.floatChannelData,
            let mono = AVAudioPCMBuffer(pcmFormat: from, frameCapacity: buffer.frameLength),
            let one = mono.floatChannelData?[0]
        else { return [] }
        mono.frameLength = buffer.frameLength
        let apart = !buffer.format.isInterleaved
        for frame in 0..<frames {
            var sum: Float = 0
            for channel in 0..<channels {
                sum += apart ? data[channel][frame] : data[0][frame * channels + channel]
            }
            one[frame] = sum / Float(channels)
        }
        let room = AVAudioFrameCount(Double(frames) * recordedRate / from.sampleRate) + 64
        guard let out = AVAudioPCMBuffer(pcmFormat: to, frameCapacity: room) else { return [] }
        var given = false
        var failure: NSError?
        converter.convert(to: out, error: &failure) { _, status in
            status.pointee = given ? .noDataNow : .haveData
            defer { given = true }
            return given ? nil : mono
        }
        guard failure == nil, let made = out.floatChannelData?[0] else { return [] }
        return Array(UnsafeBufferPointer(start: made, count: Int(out.frameLength)))
    }
}

/// Writes sound to an open file as AAC in ADTS.
final class AACFile {
    /// The most this format has at 16 kHz: 4 hours are about 90 MB. With less, the language of a
    /// short recording is told wrong.
    private static let bitRate = 48_000
    private let file: Int32
    private let from: AVAudioFormat
    private let to: AVAudioFormat
    private let converter: AVAudioConverter
    private(set) var bytes = 0

    init?(file: Int32) {
        let settings: [String: Any] = [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: recordedRate,
            AVNumberOfChannelsKey: 1,
        ]
        guard let from = AVAudioFormat(standardFormatWithSampleRate: recordedRate, channels: 1),
            let to = AVAudioFormat(settings: settings),
            let converter = AVAudioConverter(from: from, to: to)
        else { return nil }
        converter.bitRate = AACFile.bitRate
        (self.file, self.from, self.to, self.converter) = (file, from, to, converter)
    }

    /// Writes `samples`, or with none what the encoder still holds. False: the file takes no more.
    func write(_ samples: [Float]) -> Bool {
        var given: AVAudioPCMBuffer?
        if !samples.isEmpty {
            guard let pcm = AVAudioPCMBuffer(pcmFormat: from, frameCapacity: AVAudioFrameCount(samples.count)),
                let room = pcm.floatChannelData?[0]
            else { return false }
            samples.withUnsafeBufferPointer { room.update(from: $0.baseAddress!, count: samples.count) }
            pcm.frameLength = AVAudioFrameCount(samples.count)
            given = pcm
        }
        let ends = samples.isEmpty
        while true {
            let out = AVAudioCompressedBuffer(
                format: to, packetCapacity: 16, maximumPacketSize: converter.maximumOutputPacketSize)
            var failure: NSError?
            let status = converter.convert(to: out, error: &failure) { _, status in
                if let pcm = given {
                    given = nil
                    status.pointee = .haveData
                    return pcm
                }
                status.pointee = ends ? .endOfStream : .noDataNow
                return nil
            }
            if status == .error { return false }
            if !put(out) { return false }
            if status != .haveData || out.packetCount == 0 { return true }
        }
    }

    private func put(_ packets: AVAudioCompressedBuffer) -> Bool {
        guard packets.packetCount > 0, let described = packets.packetDescriptions else { return true }
        var all: [UInt8] = []
        for i in 0..<Int(packets.packetCount) {
            let packet = described[i]
            let size = Int(packet.mDataByteSize)
            all += AACFile.header(size)
            let start = packets.data.advanced(by: Int(packet.mStartOffset))
            all += UnsafeRawBufferPointer(start: start, count: size)
        }
        var sent = 0
        while sent < all.count {
            let wrote = all.withUnsafeBytes { Darwin.write(file, $0.baseAddress! + sent, $0.count - sent) }
            if wrote < 0 && errno == EINTR { continue }
            if wrote <= 0 { return false }
            sent += wrote
        }
        bytes += sent
        return true
    }

    /// The ADTS header of a packet: AAC-LC, 16 kHz (index 8), one channel, no checksum.
    private static func header(_ size: Int) -> [UInt8] {
        let whole = size + 7
        return [
            0xFF, 0xF1, 1 << 6 | 8 << 2, 1 << 6 | UInt8(whole >> 11), UInt8(whole >> 3 & 0xFF),
            UInt8(whole & 7) << 5 | 0x1F, 0xFC,
        ]
    }
}

/// The recording itself: its sources on one clock, and the file. It knows no device, so it runs
/// on made-up sound too.
final class Recording {
    /// The sources are mixed this long after they were heard, so that a late buffer is in time.
    private static let lag = 0.3
    private let file: AACFile
    private let tracks: [Track]
    private(set) var samples = 0

    init(file: AACFile, tracks: [Track]) {
        self.file = file
        self.tracks = tracks
    }

    var seconds: Int { samples / Int(recordedRate) }
    var full: Bool { seconds >= Limit.seconds || file.bytes >= Limit.bytes }

    /// Writes what is due `elapsed` seconds after the start. False: the file takes no more.
    func advance(to elapsed: Double) -> Bool {
        let due = Int((elapsed - Recording.lag) * recordedRate) - samples
        return due < Int(recordedRate / 10) || write(due)
    }

    /// Writes what is left up to `elapsed`, and ends the file.
    func finish(at elapsed: Double) -> Bool {
        let due = Int(elapsed * recordedRate) - samples
        return (due <= 0 || write(due)) && file.write([])
    }

    private func write(_ count: Int) -> Bool {
        var left = count
        while left > 0 {
            var out = [Float](repeating: 0, count: min(left, Int(recordedRate)))
            for track in tracks { track.mix(into: &out) }
            for i in out.indices { out[i] = max(-1, min(1, out[i])) }
            if !file.write(out) { return false }
            samples += out.count
            left -= out.count
        }
        return true
    }
}

/// The microphone macOS has chosen, opened again when it changes, sleeps or is pulled out.
final class Microphone {
    let track = Track()
    private var engine: AVAudioEngine?
    private var watch: NSObjectProtocol?
    private var opened = DispatchTime.now()
    private let lock = NSLock()
    private var changed = false

    func open() -> Bool {
        close()
        opened = .now()
        let engine = AVAudioEngine()
        let format = engine.inputNode.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0, let resampler = Resampler(rate: format.sampleRate)
        else { return false }
        let track = track
        engine.inputNode.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in
            track.push(resampler.take(buffer))
        }
        engine.prepare()
        do { try engine.start() } catch { return false }
        // The engine has stopped by the time it says so.
        watch = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            self.lock.lock()
            self.changed = true
            self.lock.unlock()
        }
        self.engine = engine
        return true
    }

    func close() {
        if let watch { NotificationCenter.default.removeObserver(watch) }
        watch = nil
        engine?.stop()
        engine = nil
        lock.lock()
        changed = false
        lock.unlock()
    }

    /// Opens it again when it has stopped, once a second at most.
    func keep() {
        lock.lock()
        let stopped = changed
        lock.unlock()
        let since = Double(DispatchTime.now().uptimeNanoseconds - opened.uptimeNanoseconds) / 1e9
        if since > 1, stopped || track.quiet > 2 { _ = open() }
    }
}

/// What the Mac plays, from every program: a Core Audio process tap, which asks for the sound of
/// the Mac only and not for its screen. A refusal is not said: macOS then gives silence.
@available(macOS 14.4, *)
final class MacSound {
    let track = Track()
    private var tap = AudioObjectID(kAudioObjectUnknown)
    private var device = AudioObjectID(kAudioObjectUnknown)
    private var reads: AudioDeviceIOProcID?
    private var format = AudioStreamBasicDescription()
    private let queue = DispatchQueue(label: "bate-voice.system")
    private var opened = DispatchTime.now()

    func open() -> Bool {
        close()
        opened = .now()
        let wanted = CATapDescription(monoGlobalTapButExcludeProcesses: [])
        wanted.isPrivate = true
        wanted.muteBehavior = .unmuted
        guard AudioHardwareCreateProcessTap(wanted, &tap) == noErr, let now = MacSound.format(of: tap) else {
            close()
            return false
        }
        format = now
        let parts: [String: Any] = [
            kAudioAggregateDeviceNameKey: "Bate meeting",
            kAudioAggregateDeviceUIDKey: UUID().uuidString,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceTapListKey: [
                [kAudioSubTapUIDKey: wanted.uuid.uuidString, kAudioSubTapDriftCompensationKey: true]
            ],
        ]
        guard AudioHardwareCreateAggregateDevice(parts as CFDictionary, &device) == noErr,
            let heard = AVAudioFormat(streamDescription: &format), heard.commonFormat == .pcmFormatFloat32,
            let resampler = Resampler(rate: heard.sampleRate)
        else {
            close()
            return false
        }
        let track = track
        let made = AudioDeviceCreateIOProcIDWithBlock(&reads, device, queue) { _, input, _, _, _ in
            if let buffer = AVAudioPCMBuffer(pcmFormat: heard, bufferListNoCopy: input, deallocator: nil) {
                track.push(resampler.take(buffer))
            }
        }
        guard made == noErr, AudioDeviceStart(device, reads) == noErr else {
            close()
            return false
        }
        return true
    }

    func close() {
        if let reads {
            AudioDeviceStop(device, reads)
            AudioDeviceDestroyIOProcID(device, reads)
        }
        reads = nil
        if device != kAudioObjectUnknown { AudioHardwareDestroyAggregateDevice(device) }
        if tap != kAudioObjectUnknown { AudioHardwareDestroyProcessTap(tap) }
        device = AudioObjectID(kAudioObjectUnknown)
        tap = AudioObjectID(kAudioObjectUnknown)
    }

    /// Opens it again when its format is another one (other headphones), or when it gives nothing
    /// while programs play (after sleep), every few seconds at most. Whether it is open.
    func keep(playing: Bool) -> Bool {
        let since = Double(DispatchTime.now().uptimeNanoseconds - opened.uptimeNanoseconds) / 1e9
        guard since > 5 else { return reads != nil }
        let now = MacSound.format(of: tap)
        let other = now.map { $0.mSampleRate != format.mSampleRate || $0.mChannelsPerFrame != format.mChannelsPerFrame }
        if other ?? true || (playing && track.quiet > 5) { return open() }
        return true
    }

    private static func format(of tap: AudioObjectID) -> AudioStreamBasicDescription? {
        var value = AudioStreamBasicDescription()
        return read(tap, kAudioTapPropertyFormat, into: &value) && value.mSampleRate > 0 ? value : nil
    }

    private static func read<T: BitwiseCopyable>(_ object: AudioObjectID, _ what: AudioObjectPropertySelector, into value: inout T) -> Bool {
        var address = AudioObjectPropertyAddress(
            mSelector: what, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var size = UInt32(MemoryLayout<T>.size)
        return AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value) == noErr
    }

    /// Whether any program plays something now, silence included.
    static func playing() -> Bool {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyProcessObjectList, mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
        let system = AudioObjectID(kAudioObjectSystemObject)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr, size > 0 else { return false }
        var programs = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &programs) == noErr else { return false }
        return programs.contains { program in
            var runs: UInt32 = 0
            return read(program, kAudioProcessPropertyIsRunningOutput, into: &runs) && runs != 0
        }
    }
}

/// The Mac's sound on a macOS that can give it, and nothing on an older one.
final class MacSource {
    private let sound: AnyObject?
    let track: Track?
    /// Seconds in which programs played and nothing was heard, since something last was.
    private var silent = 0
    private var ever = false
    private var said = ""

    init() {
        if #available(macOS 14.4, *) {
            let sound = MacSound()
            (self.sound, track) = (sound, sound.track)
            if !sound.open() { say("none") }
        } else {
            (sound, track) = (nil, nil)
            say("none")
        }
    }

    /// Once a second: keeps it open, and says what the window should know.
    func keep() {
        guard #available(macOS 14.4, *), let sound = sound as? MacSound else { return }
        let playing = MacSound.playing()
        let open = sound.keep(playing: playing)
        if sound.track.heard() {
            (silent, ever) = (0, true)
            say("heard")
        } else if !open {
            say("none")
        } else {
            if playing { silent += 1 }
            // A call has pauses; before the first sound there is more reason to doubt.
            if silent >= (ever ? 60 : 10) {
                say("silent")
            } else if said == "none" {
                say("heard")
            }
        }
    }

    func close() {
        if #available(macOS 14.4, *), let sound = sound as? MacSound { sound.close() }
    }

    private func say(_ state: String) {
        if state != said { tell("bate-voice-system " + state) }
        said = state
    }
}

func recordMeeting(system: Bool) -> Never {
    signal(SIGPIPE, SIG_IGN)
    guard askMicrophone() else { exit(3) }
    guard let file = AACFile(file: 1) else { exit(7) }
    let microphone = Microphone()
    guard microphone.open() else { exit(6) }
    let mac = system ? MacSource() : nil
    let recording = Recording(file: file, tracks: [microphone.track] + (mac?.track.map { [$0] } ?? []))

    let stop = DispatchSemaphore(value: 0)
    Thread.detachNewThread {
        // The window closes it, or is gone.
        var byte: UInt8 = 0
        while true {
            let got = Darwin.read(0, &byte, 1)
            if got == 0 || (got < 0 && errno != EINTR) { break }
        }
        stop.signal()
    }
    // This clock stands still while the Mac sleeps, and so does the recording.
    let start = DispatchTime.now()
    microphone.track.empty()
    mac?.track?.empty()
    func elapsed() -> Double { Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e9 }
    tell("bate-voice-ready")

    let disk = DispatchQueue(label: "bate-voice.disk")
    var second = 0
    var warned = false
    var lost = false
    // Seconds since the microphone gave anything but zeros: it is muted, or its permission is gone.
    var mute = 0
    while stop.wait(timeout: .now() + 0.1) == .timedOut {
        microphone.keep()
        guard recording.advance(to: elapsed()) else { exit(7) }
        if recording.full {
            tell("bate-voice-limit")
            break
        }
        if recording.seconds == second { continue }
        second = recording.seconds
        tell("bate-voice-time \(second)")
        mac?.keep()
        mute = microphone.track.heard() ? 0 : mute + 1
        let away = microphone.track.quiet > 5 || mute >= 60
        if away != lost { tell("bate-voice-microphone " + (away ? "lost" : "back")) }
        lost = away
        let left = Limit.seconds - second
        if !warned, left <= Limit.warning {
            warned = true
            tell("bate-voice-ending \(left)")
        }
        // What is written outlives this program at once, and a power cut up to here.
        if second % 30 == 0 { disk.async { fsync(1) } }
    }
    microphone.close()
    mac?.close()
    guard recording.finish(at: min(elapsed(), Double(Limit.seconds))) else { exit(7) }
    fsync(1)
    exit(0)
}
