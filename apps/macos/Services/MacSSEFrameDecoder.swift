import Foundation

/// Incremental SSE framing, independent of JSON and transport chunk boundaries.
/// Keeps empty lines (event boundaries), which AsyncBytes.lines does not promise
/// to preserve. EOF dispatches an unterminated final frame for Host compatibility.
nonisolated struct MacSSEFrameDecoder {
    static let maxBufferedBytes = 8 * 1024 * 1024

    private let maxBufferedBytes: Int
    private var line: [UInt8] = []
    private var dataLines: [String] = []
    private var bufferedFrameBytes = 0
    private var isFirstLine = true
    private var skipLF = false
    private var isFinished = false
    private var discardingOverflowFrame = false
    private var discardingLineHasBytes = false
    private(set) var didOverflow = false

    init(maxBufferedBytes: Int = Self.maxBufferedBytes) {
        self.maxBufferedBytes = max(1, maxBufferedBytes)
    }

    mutating func append(_ byte: UInt8) -> String? {
        guard !isFinished else { return nil }
        if skipLF {
            skipLF = false
            if byte == 0x0A { return nil }
        }
        if discardingOverflowFrame {
            if byte == 0x0D {
                skipLF = true
                if !discardingLineHasBytes {
                    discardingOverflowFrame = false
                }
                discardingLineHasBytes = false
                return nil
            }
            if byte == 0x0A {
                if !discardingLineHasBytes {
                    discardingOverflowFrame = false
                }
                discardingLineHasBytes = false
                return nil
            }
            discardingLineHasBytes = true
            return nil
        }
        if byte == 0x0D {
            skipLF = true
            return consumeLine()
        }
        if byte == 0x0A { return consumeLine() }
        if bufferedFrameBytes + line.count + 1 > maxBufferedBytes {
            triggerOverflow(currentLineHasBytes: true)
            return nil
        }
        line.append(byte)
        return nil
    }

    mutating func finish() -> String? {
        guard !isFinished else { return nil }
        isFinished = true
        if discardingOverflowFrame {
            line.removeAll(keepingCapacity: false)
            dataLines.removeAll(keepingCapacity: false)
            bufferedFrameBytes = 0
            return nil
        }
        if !line.isEmpty, let frame = consumeLine() { return frame }
        return dispatch()
    }

    private mutating func consumeLine() -> String? {
        defer { line.removeAll(keepingCapacity: true) }
        if isFirstLine {
            isFirstLine = false
            if line.starts(with: [0xEF, 0xBB, 0xBF]) { line.removeFirst(3) }
        }
        guard !line.isEmpty else { return dispatch() }
        guard line.first != 0x3A else { return nil } // comment
        let separator = line.firstIndex(of: 0x3A) ?? line.endIndex
        guard line[..<separator].elementsEqual([0x64, 0x61, 0x74, 0x61]) else {
            return nil
        }
        var valueStart = separator == line.endIndex ? separator : separator + 1
        if valueStart < line.endIndex, line[valueStart] == 0x20 { valueStart += 1 }
        let addedBytes = (dataLines.isEmpty ? 0 : 1) + (line.endIndex - valueStart)
        if bufferedFrameBytes + addedBytes > maxBufferedBytes {
            triggerOverflow(currentLineHasBytes: false)
            return nil
        }
        bufferedFrameBytes += addedBytes
        dataLines.append(String(decoding: line[valueStart...], as: UTF8.self))
        return nil
    }

    private mutating func dispatch() -> String? {
        guard !dataLines.isEmpty else { return nil }
        let frame = dataLines.joined(separator: "\n")
        dataLines.removeAll(keepingCapacity: true)
        bufferedFrameBytes = 0
        return frame
    }

    private mutating func triggerOverflow(currentLineHasBytes: Bool) {
        line.removeAll(keepingCapacity: false)
        dataLines.removeAll(keepingCapacity: false)
        bufferedFrameBytes = 0
        isFirstLine = false
        didOverflow = true
        discardingOverflowFrame = true
        discardingLineHasBytes = currentLineHasBytes
    }
}
