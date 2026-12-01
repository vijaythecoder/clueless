import AVFoundation
import CoreGraphics
import CoreMedia
import Darwin
import Foundation
import ScreenCaptureKit

enum AudioSource: String, Encodable, Sendable {
    case mic
    case system
}

struct Packet: Encodable, Sendable {
    let kind: String
    let source: AudioSource
    var audio: String?
    var message: String?
}

final class PacketWriter: @unchecked Sendable {
    private let queue = DispatchQueue(label: "com.clueless.desktop-audio.stdout", qos: .userInitiated)
    private let slots = DispatchSemaphore(value: 64)
    private let encoder = JSONEncoder()

    @discardableResult
    func send(_ packet: Packet) -> Bool {
        let isAudio = packet.kind == "pcm"
        if isAudio && slots.wait(timeout: .now()) != .success {
            return false
        }
        queue.async {
            defer { if isAudio { self.slots.signal() } }
            do {
                var line = try self.encoder.encode(packet)
                line.append(10)
                try FileHandle.standardOutput.write(contentsOf: line)
            } catch {
                // The process that consumes this pipe has gone away.
                exit(EXIT_FAILURE)
            }
        }
        return true
    }
}

final class CaptureSource: @unchecked Sendable {
    private let source: AudioSource
    private let writer: PacketWriter
    private let lock = NSLock()
    private let encoder = PcmEncoder()
    private var active = false
    private var failed = false

    init(_ source: AudioSource, writer: PacketWriter) {
        self.source = source
        self.writer = writer
    }

    func ready() {
        lock.lock()
        defer { lock.unlock() }
        guard !failed else { return }
        writer.send(Packet(kind: "ready", source: source))
        active = true
    }

    func emit(_ buffer: AVAudioPCMBuffer) {
        lock.lock()
        defer { lock.unlock() }
        guard active else { return }
        do {
            let data = try encoder.encode(buffer)
            guard !data.isEmpty else { return }
            if !writer.send(Packet(kind: "pcm", source: source, audio: data.base64EncodedString())) {
                failLocked("The app stopped receiving this audio stream.")
            }
        } catch {
            failLocked("Could not convert captured audio to 24 kHz PCM.")
        }
    }

    func fail(_ message: String) {
        lock.lock()
        defer { lock.unlock() }
        failLocked(message)
    }

    private func failLocked(_ message: String) {
        guard !failed else { return }
        failed = true
        active = false
        writer.send(Packet(kind: "error", source: source, message: message))
    }
}

@MainActor
final class MicrophoneCapture {
    private let source: CaptureSource
    private let engine = AVAudioEngine()

    init(source: CaptureSource) {
        self.source = source
    }

    func start() async {
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            source.fail("Allow microphone access for Clueless in System Settings → Privacy & Security → Microphone.")
            return
        }
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            source.fail("No active microphone input is available.")
            return
        }
        input.installTap(onBus: 0, bufferSize: 1_024, format: format) { [source] buffer, _ in
            source.emit(buffer)
        }
        do {
            try engine.start()
            source.ready()
        } catch {
            input.removeTap(onBus: 0)
            source.fail("The selected microphone could not be started.")
        }
    }
}

final class SystemAudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    private let source: CaptureSource
    private let sampleQueue = DispatchQueue(label: "com.clueless.desktop-audio.system", qos: .userInitiated)
    private var stream: SCStream?

    init(source: CaptureSource) {
        self.source = source
    }

    @MainActor
    func start() async {
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
            let display = content.displays.first { $0.displayID == CGMainDisplayID() } ?? content.displays.first
            guard let display else {
                source.fail("No display is available for system audio capture.")
                return
            }
            let filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
            let configuration = SCStreamConfiguration()
            configuration.capturesAudio = true
            configuration.excludesCurrentProcessAudio = true
            configuration.sampleRate = Int(PcmEncoder.sampleRate)
            configuration.channelCount = 1
            let stream = SCStream(filter: filter, configuration: configuration, delegate: self)
            try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: sampleQueue)
            self.stream = stream
            try await stream.startCapture()
            source.ready()
        } catch {
            if !CGPreflightScreenCaptureAccess() {
                source.fail("Allow Clueless in System Settings → Privacy & Security → Screen & System Audio Recording, then reopen the app.")
            } else {
                source.fail("ScreenCaptureKit could not start system audio.")
            }
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: any Error) {
        source.fail("System audio capture stopped unexpectedly.")
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, CMSampleBufferDataIsReady(sample) else { return }
        let count = CMSampleBufferGetNumSamples(sample)
        guard count > 0, count <= Int(Int32.max),
              let description = CMSampleBufferGetFormatDescription(sample)
        else { return }
        let format = AVAudioFormat(cmAudioFormatDescription: description)
        guard let audio = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count))
        else { return }
        audio.frameLength = AVAudioFrameCount(count)
        let result = CMSampleBufferCopyPCMDataIntoAudioBufferList(
            sample, at: 0, frameCount: Int32(count), into: audio.mutableAudioBufferList
        )
        guard result == noErr else {
            source.fail("Could not read PCM from the system audio stream.")
            return
        }
        source.emit(audio)
    }
}

@main
enum CluelessAudioCapture {
    @MainActor
    static func main() async {
        DispatchQueue.global(qos: .userInitiated).async {
            // A closed parent pipe ends capture even while a permission dialog is waiting.
            while let data = try? FileHandle.standardInput.read(upToCount: 4_096), !data.isEmpty {}
            exit(EXIT_SUCCESS)
        }

        let writer = PacketWriter()
        let microphone = MicrophoneCapture(source: CaptureSource(.mic, writer: writer))
        let system = CommandLine.arguments.contains("--microphone-only")
            ? nil
            : SystemAudioCapture(source: CaptureSource(.system, writer: writer))
        async let micStarted: Void = microphone.start()
        async let systemStarted: Void? = system?.start()
        _ = await (micStarted, systemStarted)

        // Keep the selected capture sources alive while stdin belongs to the parent app.
        while true {
            try? await Task.sleep(for: .seconds(60))
            withExtendedLifetime((microphone, system)) {}
        }
    }
}
