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
        guard !failed, !active else { return }
        writer.send(Packet(kind: "ready", source: source))
        active = true
    }

    func emit(_ sample: CMSampleBuffer, readyOnFirstBuffer: Bool = false) {
        guard CMSampleBufferDataIsReady(sample) else { return }
        let count = CMSampleBufferGetNumSamples(sample)
        guard count > 0, count <= Int(Int32.max),
              let description = CMSampleBufferGetFormatDescription(sample)
        else { return }
        let format = AVAudioFormat(cmAudioFormatDescription: description)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count))
        else { return }
        buffer.frameLength = AVAudioFrameCount(count)
        guard CMSampleBufferCopyPCMDataIntoAudioBufferList(
            sample, at: 0, frameCount: Int32(count), into: buffer.mutableAudioBufferList
        ) == noErr else {
            fail("Could not read PCM from the \(source == .mic ? "microphone" : "system audio") stream.")
            return
        }

        lock.lock()
        defer { lock.unlock() }
        guard !failed, active || readyOnFirstBuffer else { return }
        do {
            let data = try encoder.encode(buffer)
            guard !data.isEmpty else { return }
            if !active {
                writer.send(Packet(kind: "ready", source: source))
                active = true
            }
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

final class MicrophoneCapture: NSObject, AVCaptureAudioDataOutputSampleBufferDelegate, @unchecked Sendable {
    private let source: CaptureSource
    private let deviceName: String?
    private let session = AVCaptureSession()
    private let sessionQueue = DispatchQueue(label: "com.clueless.desktop-audio.microphone-session", qos: .userInitiated)
    private let sampleQueue = DispatchQueue(label: "com.clueless.desktop-audio.microphone", qos: .userInitiated)
    private var runtimeErrorObserver: NSObjectProtocol?

    init(source: CaptureSource, deviceName: String?) {
        self.source = source
        self.deviceName = deviceName
    }

    deinit {
        if let runtimeErrorObserver {
            NotificationCenter.default.removeObserver(runtimeErrorObserver)
        }
    }

    func start() async {
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            source.fail("Allow microphone access for Clueless in System Settings → Privacy & Security → Microphone.")
            return
        }

        sessionQueue.async { [self] in
            startSession()
        }
    }

    private func selectedDevice() -> AVCaptureDevice? {
        let defaultDevice = AVCaptureDevice.default(for: .audio)
        guard let deviceName else { return defaultDevice }
        if let defaultDevice, defaultDevice.localizedName.caseInsensitiveCompare(deviceName) == .orderedSame {
            return defaultDevice
        }
        let discovery = AVCaptureDevice.DiscoverySession(
            deviceTypes: [.microphone, .external], mediaType: .audio, position: .unspecified
        )
        return discovery.devices.first {
            $0.localizedName.caseInsensitiveCompare(deviceName) == .orderedSame
        }
    }

    private func startSession() {
        guard deviceName != "" else {
            source.fail("Provide a microphone display name after --microphone-device.")
            return
        }
        guard let device = selectedDevice() else {
            source.fail(deviceName == nil
                ? "No default microphone input is available."
                : "The requested microphone is unavailable.")
            return
        }
        do {
            let input = try AVCaptureDeviceInput(device: device)
            guard session.canAddInput(input) else {
                source.fail("The selected microphone could not be added to the capture session.")
                return
            }
            session.addInput(input)
            let output = AVCaptureAudioDataOutput()
            output.audioSettings = nil
            output.setSampleBufferDelegate(self, queue: sampleQueue)
            guard session.canAddOutput(output) else {
                source.fail("The capture session could not expose microphone samples.")
                return
            }
            session.addOutput(output)
            runtimeErrorObserver = NotificationCenter.default.addObserver(
                forName: AVCaptureSession.runtimeErrorNotification, object: session, queue: nil
            ) { [source] _ in
                source.fail("The microphone capture session encountered an error.")
            }
            session.startRunning()
            if !session.isRunning {
                source.fail("The selected microphone could not be started.")
            }
        } catch {
            source.fail("The selected microphone could not be opened.")
        }
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer, from connection: AVCaptureConnection) {
        source.emit(sample, readyOnFirstBuffer: true)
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
        guard type == .audio else { return }
        source.emit(sample)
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
        let arguments = CommandLine.arguments
        let microphoneOnly = arguments.contains("--microphone-only")
        var deviceName: String?
        if microphoneOnly, let index = arguments.firstIndex(of: "--microphone-device") {
            deviceName = arguments.dropFirst(index + 1).first
                .flatMap { $0.hasPrefix("--") ? nil : $0 } ?? ""
        }
        let microphone = MicrophoneCapture(source: CaptureSource(.mic, writer: writer), deviceName: deviceName)
        let system = microphoneOnly ? nil : SystemAudioCapture(source: CaptureSource(.system, writer: writer))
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
