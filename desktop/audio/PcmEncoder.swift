import AVFoundation
import Foundation

enum PcmEncodingError: Error {
    case unsupportedFormat
    case conversionFailed
}

final class PcmEncoder {
    static let sampleRate: Double = 24_000

    private let outputFormat = AVAudioFormat(
        commonFormat: .pcmFormatInt16,
        sampleRate: sampleRate,
        channels: 1,
        interleaved: false
    )!
    private var converter: AVAudioConverter?

    func encode(_ input: AVAudioPCMBuffer) throws -> Data {
        guard input.frameLength > 0 else { return Data() }

        if converter?.inputFormat != input.format {
            converter = AVAudioConverter(from: input.format, to: outputFormat)
            converter?.primeMethod = .none
        }
        guard let converter else { throw PcmEncodingError.unsupportedFormat }

        let frameEstimate = ceil(Double(input.frameLength) * Self.sampleRate / input.format.sampleRate)
        guard frameEstimate.isFinite,
              frameEstimate > 0,
              frameEstimate < Double(AVAudioFrameCount.max) - 32,
              let output = AVAudioPCMBuffer(
                  pcmFormat: outputFormat,
                  frameCapacity: AVAudioFrameCount(frameEstimate) + 32
              )
        else {
            throw PcmEncodingError.unsupportedFormat
        }

        var pendingInput: AVAudioPCMBuffer? = input
        var error: NSError?
        let result = converter.convert(to: output, error: &error) { _, status in
            defer { pendingInput = nil }
            status.pointee = pendingInput == nil ? .noDataNow : .haveData
            return pendingInput
        }
        guard result != .error, let channel = output.int16ChannelData?.pointee else {
            throw error ?? PcmEncodingError.conversionFailed as NSError
        }
        // All macOS targets for this helper use little-endian PCM.
        return Data(bytes: channel, count: Int(output.frameLength) * MemoryLayout<Int16>.size)
    }
}
