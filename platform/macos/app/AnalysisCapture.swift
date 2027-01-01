import AudioToolbox
import CoreAudio
import Darwin
import Foundation
import Synchronization

struct AnalysisDevice: Equatable {
    enum Match: Equatable { case missing, ambiguous, found(AnalysisDevice) }

    let id: AudioDeviceID
    let rate: Double

    static func find() -> Match {
        let system = AudioObjectID(kAudioObjectSystemObject)
        var address = property(kAudioHardwarePropertyDevices)
        var bytes: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &bytes) == noErr else { return .missing }
        var devices = [AudioDeviceID](repeating: 0, count: Int(bytes) / MemoryLayout<AudioDeviceID>.size)
        guard !devices.isEmpty, devices.withUnsafeMutableBytes({ buffer in
            AudioObjectGetPropertyData(system, &address, 0, nil, &bytes, buffer.baseAddress!)
        }) == noErr else { return .missing }
        var match: AudioDeviceID?
        for id in devices.prefix(Int(bytes) / MemoryLayout<AudioDeviceID>.size) {
            address = property(kAudioDevicePropertyModelUID)
            var uid: Unmanaged<CFString>?
            var size = UInt32(MemoryLayout.size(ofValue: uid))
            guard AudioObjectGetPropertyData(id, &address, 0, nil, &size, &uid) == noErr,
                  uid?.takeRetainedValue() as String? == "iD2:2708:0015" else { continue }
            guard match == nil else { return .ambiguous }
            match = id
        }
        guard let id = match else { return .missing }
        address = property(kAudioDevicePropertyNominalSampleRate)
        var rate = 0.0
        bytes = UInt32(MemoryLayout<Double>.size)
        guard AudioObjectGetPropertyData(id, &address, 0, nil, &bytes, &rate) == noErr,
              rate.isFinite, rate > 0 else { return .missing }
        return .found(Self(id: id, rate: rate))
    }

    private static func property(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                   mElement: kAudioObjectPropertyElementMain)
    }
}

final class AnalysisWake: @unchecked Sendable {
    private let semaphore: semaphore_t
    private let pending = Atomic(false)

    init() {
        var port: semaphore_t = 0
        precondition(semaphore_create(mach_task_self_, &port, SYNC_POLICY_FIFO, 0) == KERN_SUCCESS)
        semaphore = port
    }

    deinit { semaphore_destroy(mach_task_self_, semaphore) }

    func signal() {
        if !pending.exchange(true, ordering: .acquiringAndReleasing) { semaphore_signal(semaphore) }
    }

    func wait(milliseconds: UInt32) {
        semaphore_timedwait(semaphore, mach_timespec_t(tv_sec: 0, tv_nsec: Int32(milliseconds * 1_000_000)))
        pending.store(false, ordering: .releasing)
    }
}

// Core Audio is the only producer. Only the measurement thread reads and releases samples.
final class AnalysisRing {
    static let capacity = 524_288
    private let left = UnsafeMutablePointer<Float>.allocate(capacity: capacity)
    private let right = UnsafeMutablePointer<Float>.allocate(capacity: capacity)
    private let gaps = UnsafeMutablePointer<UInt8>.allocate(capacity: capacity)
    private let written = Atomic(0)
    private let read = Atomic(0)
    private let lost = Atomic(UInt64(0))
    private var expected: Double?
    private var gap = false
    private let wake: AnalysisWake

    init(wake: AnalysisWake) {
        self.wake = wake
        left.initialize(repeating: 0, count: Self.capacity)
        right.initialize(repeating: 0, count: Self.capacity)
        gaps.initialize(repeating: 0, count: Self.capacity)
    }

    deinit { left.deallocate(); right.deallocate(); gaps.deallocate() }

    var dropped: UInt64 { lost.load(ordering: .relaxed) }

    private func lose(_ frames: UInt64) {
        lost.wrappingAdd(frames, ordering: .relaxed)
        gap = true
    }

    func timestamp(_ time: AudioTimeStamp, frames: UInt32) {
        if time.mFlags.contains(.sampleTimeValid) {
            if let expected {
                let difference = time.mSampleTime - expected
                if abs(difference) >= 1 { lose(difference > 0 ? UInt64(difference.rounded()) : 1) }
            }
            expected = time.mSampleTime + Double(frames)
        } else if expected != nil {
            lose(1)
            expected = nil
        }
    }

    func failed(_ frames: UInt32) {
        lose(UInt64(max(frames, 1)))
        wake.signal()
    }

    func append(_ interleaved: UnsafePointer<Float>, frames: Int, channels: Int, first: Int) {
        let start = written.load(ordering: .relaxed)
        let available = Self.capacity - (start - read.load(ordering: .acquiring))
        let count = min(frames, available)
        if count > 0 {
            let mask = Self.capacity - 1
            for i in 0..<count {
                let index = (start + i) & mask
                left[index] = interleaved[i * channels + first]
                right[index] = interleaved[i * channels + first + 1]
                gaps[index] = i == 0 && gap ? 1 : 0
            }
            gap = false
            written.store(start + count, ordering: .releasing)
        }
        if count < frames { lose(UInt64(frames - count)) }
        wake.signal()
    }

    func consume(_ body: (UnsafePointer<Float>, UnsafePointer<Float>, UnsafePointer<UInt8>, Int) -> Void) -> Int {
        let start = read.load(ordering: .relaxed)
        let end = written.load(ordering: .acquiring)
        var cursor = start
        while cursor < end {
            let i = cursor & (Self.capacity - 1)
            let count = min(end - cursor, Self.capacity - i)
            body(left + i, right + i, gaps + i, count)
            cursor += count
            read.store(cursor, ordering: .releasing)
        }
        return end - start
    }
}

final class AnalysisCapture {
    enum Failure: LocalizedError {
        case channels, coreAudio(OSStatus)

        var errorDescription: String? {
            switch self {
            case .channels: "The iD2 does not expose this input pair in its current configuration."
            case .coreAudio(let status): "Could not read the iD2 input (Core Audio error \(status))."
            }
        }
    }

    private let unit: AudioUnit
    private let input: UnsafeMutablePointer<Float>
    private let maximumFrames: UInt32
    private let channels: Int
    private let first: Int
    let ring: AnalysisRing
    let sampleRate: Double
    private let deviceID: AudioDeviceID
    private let invalidation: Invalidation
    private let listener: AudioObjectPropertyListenerBlock
    private let listenerQueue = DispatchQueue.global(qos: .userInitiated)
    private var watched: [AudioObjectPropertyAddress] = []
    private var running = false

    private final class Invalidation: Sendable { let changed = Atomic(false) }

    var invalidated: Bool { invalidation.changed.load(ordering: .acquiring) }

    init(device: AnalysisDevice, first: Int, wake: AnalysisWake) throws {
        ring = AnalysisRing(wake: wake)
        deviceID = device.id
        let event = Invalidation()
        invalidation = event
        listener = { _, _ in
            event.changed.store(true, ordering: .releasing)
            wake.signal()
        }
        var description = AudioComponentDescription(componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput, componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0, componentFlagsMask: 0)
        var instance: AudioUnit?
        guard let component = AudioComponentFindNext(nil, &description) else {
            throw Failure.coreAudio(kAudioUnitErr_FailedInitialization)
        }
        try Self.check(AudioComponentInstanceNew(component, &instance))
        guard let instance else { throw Failure.coreAudio(kAudioUnitErr_FailedInitialization) }

        do {
            // Enable input only: never open an output or change the device's format or rate.
            var one: UInt32 = 1, zero: UInt32 = 0
            try Self.set(instance, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &one)
            try Self.set(instance, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &zero)
            var id = device.id
            try Self.set(instance, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &id)
            var format = AudioStreamBasicDescription()
            var size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
            try Self.check(AudioUnitGetProperty(instance, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 1, &format, &size))
            guard abs(format.mSampleRate - device.rate) < 0.1 else { throw Failure.coreAudio(kAudioUnitErr_FormatNotSupported) }
            guard format.mChannelsPerFrame >= first + 2 else { throw Failure.channels }
            let stride = format.mChannelsPerFrame * UInt32(MemoryLayout<Float>.size)
            format = AudioStreamBasicDescription(mSampleRate: format.mSampleRate, mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagsNativeFloatPacked, mBytesPerPacket: stride, mFramesPerPacket: 1,
                mBytesPerFrame: stride, mChannelsPerFrame: format.mChannelsPerFrame, mBitsPerChannel: 32, mReserved: 0)
            try Self.set(instance, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1, &format)
            var maximum: UInt32 = 4096
            var bufferFrames: UInt32 = 0
            var address = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyBufferFrameSize,
                mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
            size = UInt32(MemoryLayout<UInt32>.size)
            if AudioObjectGetPropertyData(id, &address, 0, nil, &size, &bufferFrames) == noErr {
                maximum = max(maximum, bufferFrames)
            }
            try Self.set(instance, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0, &maximum)
            unit = instance
            sampleRate = format.mSampleRate
            maximumFrames = maximum
            channels = Int(format.mChannelsPerFrame)
            input = .allocate(capacity: Int(maximum) * channels)
            self.first = first
        } catch {
            AudioComponentInstanceDispose(instance)
            throw error
        }
    }

    func start() throws {
        for selector in [kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyDeviceIsAlive] {
            var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                                     mElement: kAudioObjectPropertyElementMain)
            if AudioObjectAddPropertyListenerBlock(deviceID, &address, listenerQueue, listener) == noErr {
                watched.append(address)
            }
        }
        var callback = AURenderCallbackStruct(inputProc: { context, flags, time, _, frames, _ in
            Unmanaged<AnalysisCapture>.fromOpaque(context).takeUnretainedValue().render(flags, time, frames)
        }, inputProcRefCon: Unmanaged.passUnretained(self).toOpaque())
        try Self.set(unit, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 0, &callback)
        try Self.check(AudioUnitInitialize(unit))
        try Self.check(AudioOutputUnitStart(unit))
        running = true
    }

    func stop() {
        if running {
            AudioOutputUnitStop(unit)
            running = false
        }
    }

    deinit {
        stop()
        for var address in watched {
            AudioObjectRemovePropertyListenerBlock(deviceID, &address, listenerQueue, listener)
        }
        AudioUnitUninitialize(unit)
        AudioComponentInstanceDispose(unit)
        input.deallocate()
    }

    private func render(_ flags: UnsafeMutablePointer<AudioUnitRenderActionFlags>,
                        _ time: UnsafePointer<AudioTimeStamp>, _ frames: UInt32) -> OSStatus {
        ring.timestamp(time.pointee, frames: frames)
        if invalidated {
            ring.failed(frames)
            return noErr
        }
        guard frames <= maximumFrames else {
            ring.failed(frames)
            return kAudioUnitErr_TooManyFramesToProcess
        }
        var buffers = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: UInt32(channels),
            mDataByteSize: frames * UInt32(channels * MemoryLayout<Float>.size), mData: input))
        let result = AudioUnitRender(unit, flags, time, 1, frames, &buffers)
        if result == noErr { ring.append(input, frames: Int(frames), channels: channels, first: first) }
        else { ring.failed(frames) }
        return result
    }

    private static func check(_ code: OSStatus) throws {
        guard code == noErr else { throw Failure.coreAudio(code) }
    }

    private static func set<T>(_ unit: AudioUnit, _ property: AudioUnitPropertyID, _ scope: AudioUnitScope,
                               _ element: AudioUnitElement, _ value: inout T) throws {
        try withUnsafeBytes(of: &value) { buffer in
            try check(AudioUnitSetProperty(unit, property, scope, element, buffer.baseAddress!, UInt32(buffer.count)))
        }
    }
}
