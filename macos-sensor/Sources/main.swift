import Foundation
import Darwin
import AppKit
import ApplicationServices
import CoreGraphics
import CoreImage
import CoreVideo
import ImageIO
import CoreAudio
import AudioToolbox
import CoreMedia
import AVFoundation
import Vision
import EventKit
import ScreenCaptureKit

// ============================================================================
// backtext-macos-sensor — Native Apple Silicon macOS Sensor Binary
// Frameworks: ScreenCaptureKit, Vision OCR, AXUIElement, CoreAudio, AVFoundation, EventKit
// ============================================================================

struct JSONOut {
    static func emit(_ obj: Any) {
        if let data = try? JSONSerialization.data(withJSONObject: obj, options: []),
           let str = String(data: data, encoding: .utf8) {
            print(str)
            fflush(stdout)
        } else {
            print("{}")
            fflush(stdout)
        }
    }
}

func jsonNullable<T>(_ value: T?) -> Any {
    if let v = value {
        return v
    }
    return NSNull()
}

func secureTempRoot() -> URL {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("backtext-\(getuid())", isDirectory: true)
    try? FileManager.default.createDirectory(
        at: dir,
        withIntermediateDirectories: true,
        attributes: [.posixPermissions: NSNumber(value: 0o700)]
    )
    chmod(dir.path, 0o700)
    return dir
}

func secureTempDir(_ subdir: String) -> URL {
    let dir = secureTempRoot().appendingPathComponent(subdir, isDirectory: true)
    try? FileManager.default.createDirectory(
        at: dir,
        withIntermediateDirectories: true,
        attributes: [.posixPermissions: NSNumber(value: 0o700)]
    )
    chmod(dir.path, 0o700)
    return dir
}

func secureTempFilePath(_ filename: String) -> String {
    return secureTempRoot().appendingPathComponent(filename, isDirectory: false).path
}

func deviceHasInputChannels(_ deviceID: AudioDeviceID) -> Bool {
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyStreamConfiguration,
        mScope: kAudioDevicePropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain
    )
    var dataSize: UInt32 = 0
    let sizeStatus = AudioObjectGetPropertyDataSize(deviceID, &addr, 0, nil, &dataSize)
    guard sizeStatus == noErr, dataSize >= UInt32(MemoryLayout<AudioBufferList>.size) else {
        return false
    }
    var raw = Data(count: Int(dataSize))
    let readStatus: OSStatus = raw.withUnsafeMutableBytes { buf -> OSStatus in
        guard let base = buf.baseAddress else { return -1 }
        return AudioObjectGetPropertyData(deviceID, &addr, 0, nil, &dataSize, base)
    }
    guard readStatus == noErr else { return false }
    return raw.withUnsafeBytes { buf -> Bool in
        guard let ptr = buf.bindMemory(to: AudioBufferList.self).baseAddress else { return false }
        let list = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: ptr))
        for audioBuf in list {
            if audioBuf.mNumberChannels > 0 {
                return true
            }
        }
        return false
    }
}

func isDeviceRunningSomewhere(_ deviceID: AudioDeviceID) -> Bool {
    var isRunning: UInt32 = 0
    var runSize = UInt32(MemoryLayout<UInt32>.size)
    var runAddr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyDeviceIsRunningSomewhere,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    let runStatus = AudioObjectGetPropertyData(deviceID, &runAddr, 0, nil, &runSize, &isRunning)
    return runStatus == noErr && isRunning != 0
}

func isDefaultMicRunning() -> Bool {
    var deviceID = AudioDeviceID(0)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultInputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    let status = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &size,
        &deviceID
    )
    guard status == noErr, deviceID != 0 else { return false }
    return isDeviceRunningSomewhere(deviceID)
}

func isAnyInputDeviceRunning() -> Bool {
    if isDefaultMicRunning() {
        return true
    }
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var dataSize: UInt32 = 0
    let sizeStatus = AudioObjectGetPropertyDataSize(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &dataSize
    )
    guard sizeStatus == noErr, dataSize > 0 else { return false }
    let count = Int(dataSize) / MemoryLayout<AudioDeviceID>.size
    var devices = [AudioDeviceID](repeating: 0, count: count)
    let status = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &dataSize,
        &devices
    )
    guard status == noErr else { return false }
    for dev in devices {
        if dev != 0 && deviceHasInputChannels(dev) && isDeviceRunningSomewhere(dev) {
            return true
        }
    }
    return false
}

struct ActiveMicProcess {
    let pid: Int32
    let bundleID: String
    let command: String
}

func processCommandName(for pid: Int32) -> String {
    var pathBuf = [CChar](repeating: 0, count: 4096)
    let len = proc_pidpath(pid, &pathBuf, UInt32(pathBuf.count))
    if len > 0 {
        pathBuf[pathBuf.count - 1] = 0
        return String(cString: pathBuf)
    }
    if let app = NSRunningApplication(processIdentifier: pid),
       let execPath = app.executableURL?.path, !execPath.isEmpty {
        return execPath
    }
    return ""
}

func isIgnoredSelfOrSystemMicProcess(bundleID: String, command: String) -> Bool {
    let bLow = bundleID.lowercased()
    let cLow = command.lowercased()
    if bLow.hasPrefix("ai.backtext.") || cLow.contains("backtext") {
        return true
    }
    // macOS system audio / dictation / ScreenCaptureKit / accessibility helper processes
    let ignoredSuffixes = [
        "/replayd",
        "/coreaudiod",
        "/audiomxd",
        "/mediaremoted",
        "/screencaptureui",
        "/controlcenter",
        "/universalaccessd",
        "/assistantd",
        "/voicebankingd",
        "/speechsynthesisd"
    ]
    let ignoredExact = [
        "replayd",
        "coreaudiod",
        "audiomxd",
        "mediaremoted",
        "screencaptureui",
        "controlcenter",
        "universalaccessd",
        "assistantd",
        "voicebankingd",
        "speechsynthesisd"
    ]
    if ignoredExact.contains(cLow) || ignoredSuffixes.contains(where: { cLow.hasSuffix($0) }) {
        return true
    }
    if cLow.contains("siri")
        || cLow.contains("dictationim")
        || bLow.contains("com.apple.siri")
        || bLow.contains("com.apple.speech")
        || bLow.contains("com.apple.controlcenter")
        || bLow.contains("com.apple.screencaptureui")
        || bLow.contains("com.apple.accessibility")
        || bLow.contains("com.apple.assistant")
    {
        return true
    }
    return false
}

/// On macOS 14.2+, enumerates per-process CoreAudio objects actively using microphone input
/// while excluding backtext's own recording processes (`backtext-macos-sensor`, `backtext-desktop`).
/// Returns `nil` if the per-process API is unavailable (macOS 13 fallback).
func activeExternalMicProcesses(pidMap: [Int32: (String, String)]) -> [ActiveMicProcess]? {
    if #available(macOS 14.2, *) {
        let systemObj = AudioObjectID(kAudioObjectSystemObject)
        var listAddr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyProcessObjectList,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var dataSize: UInt32 = 0
        let sizeStatus = AudioObjectGetPropertyDataSize(systemObj, &listAddr, 0, nil, &dataSize)
        guard sizeStatus == noErr else { return nil }
        let count = Int(dataSize) / MemoryLayout<AudioObjectID>.size
        if count == 0 { return [] }
        var procObjects = [AudioObjectID](repeating: 0, count: count)
        let status = AudioObjectGetPropertyData(systemObj, &listAddr, 0, nil, &dataSize, &procObjects)
        guard status == noErr else { return nil }

        let selfPid = getpid()
        var active: [ActiveMicProcess] = []
        for obj in procObjects {
            var isRunningInput: UInt32 = 0
            var runSize = UInt32(MemoryLayout<UInt32>.size)
            var runAddr = AudioObjectPropertyAddress(
                mSelector: kAudioProcessPropertyIsRunningInput,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            let runStatus = AudioObjectGetPropertyData(obj, &runAddr, 0, nil, &runSize, &isRunningInput)
            if runStatus != noErr || isRunningInput == 0 { continue }

            var pidVal: pid_t = 0
            var pidSize = UInt32(MemoryLayout<pid_t>.size)
            var pidAddr = AudioObjectPropertyAddress(
                mSelector: kAudioProcessPropertyPID,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            let pidStatus = AudioObjectGetPropertyData(obj, &pidAddr, 0, nil, &pidSize, &pidVal)
            if pidStatus != noErr || pidVal <= 0 || pidVal == selfPid { continue }

            let mapped = pidMap[pidVal]
            let bundleID = mapped?.0 ?? ""
            let cmd = processCommandName(for: pidVal)
            if isIgnoredSelfOrSystemMicProcess(bundleID: bundleID, command: cmd) {
                continue
            }
            active.append(ActiveMicProcess(pid: pidVal, bundleID: bundleID, command: cmd))
        }
        return active
    }
    return nil
}

func computeDHash64(from cgImage: CGImage) -> UInt64 {
    let w = 9
    let h = 8
    var pixels = [UInt8](repeating: 0, count: w * h)
    let colorSpace = CGColorSpaceCreateDeviceGray()
    guard let ctx = CGContext(
        data: &pixels,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w,
        space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.none.rawValue
    ) else { return 0 }

    ctx.interpolationQuality = .low
    ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: w, height: h))

    var hash: UInt64 = 0
    var bit = 0
    for row in 0..<8 {
        for col in 0..<8 {
            let left = pixels[row * w + col]
            let right = pixels[row * w + col + 1]
            if left > right {
                hash |= (UInt64(1) << UInt64(bit))
            }
            bit += 1
        }
    }
    return hash
}

private struct OcrTextFragment {
    let text: String
    let minX: CGFloat
    let maxX: CGFloat
    let midY: CGFloat
    let height: CGFloat
}

func runVisionOCR(on cgImage: CGImage, customWords: [String] = [], fast: Bool = false) -> String {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = fast ? .fast : .accurate
    if #available(macOS 13.0, *) {
        request.revision = VNRecognizeTextRequestRevision3
        request.automaticallyDetectsLanguage = !fast
    }
    request.recognitionLanguages = ["de-DE", "en-US"]
    request.usesLanguageCorrection = !fast
    request.minimumTextHeight = fast ? 0.012 : 0.0
    if !fast && !customWords.isEmpty {
        request.customWords = Array(customWords.prefix(64))
    }

    let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
    do {
        try handler.perform([request])
        let fragments: [OcrTextFragment] = (request.results ?? []).compactMap { obs in
            guard let cand = obs.topCandidates(1).first, cand.confidence >= 0.30 else {
                return nil
            }
            let text = cand.string.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { return nil }
            let box = obs.boundingBox
            return OcrTextFragment(
                text: text,
                minX: box.minX,
                maxX: box.maxX,
                midY: box.midY,
                height: box.height
            )
        }.sorted { $0.midY > $1.midY }

        var rows: [[OcrTextFragment]] = []
        for frag in fragments {
            if let lastRow = rows.last, let anchor = lastRow.first {
                let avgH = max(frag.height, anchor.height)
                if abs(frag.midY - anchor.midY) <= avgH * 0.55 {
                    rows[rows.count - 1].append(frag)
                    continue
                }
            }
            rows.append([frag])
        }

        let lines: [String] = rows.map { row in
            let sorted = row.sorted { $0.minX < $1.minX }
            var line = ""
            var prevMaxX: CGFloat? = nil
            var refH: CGFloat = 0.02
            for frag in sorted {
                if let pMax = prevMaxX {
                    let gap = frag.minX - pMax
                    if gap > max(refH * 0.85, 0.018) {
                        line += "  "
                    } else {
                        line += " "
                    }
                }
                line += frag.text
                prevMaxX = max(prevMaxX ?? frag.maxX, frag.maxX)
                refH = max(refH, frag.height)
            }
            return line
        }
        return lines.joined(separator: "\n")
    } catch {
        return ""
    }
}

func jpegBase64(from cgImage: CGImage, maxWidth: CGFloat = 1280, quality: Double = 0.80) -> String? {
    let origW = CGFloat(cgImage.width)
    let origH = CGFloat(cgImage.height)
    guard origW > 0, origH > 0 else { return nil }
    let scale = min(1.0, maxWidth / max(1.0, origW))
    let targetW = max(2, Int((origW * scale).rounded()))
    let targetH = max(2, Int((origH * scale).rounded()))

    let imageToEncode: CGImage
    if targetW < cgImage.width || targetH < cgImage.height {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
        if let ctx = CGContext(
            data: nil,
            width: targetW,
            height: targetH,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: bitmapInfo.rawValue
        ) {
            ctx.interpolationQuality = .high
            ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: targetW, height: targetH))
            imageToEncode = ctx.makeImage() ?? cgImage
        } else {
            imageToEncode = cgImage
        }
    } else {
        imageToEncode = cgImage
    }

    let outData = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(
        outData as CFMutableData,
        "public.jpeg" as CFString,
        1,
        nil
    ) else {
        return nil
    }
    let opts: [CFString: Any] = [
        kCGImageDestinationLossyCompressionQuality: quality
    ]
    CGImageDestinationAddImage(dest, imageToEncode, opts as CFDictionary)
    guard CGImageDestinationFinalize(dest) else {
        return nil
    }
    return "data:image/jpeg;base64," + (outData as Data).base64EncodedString()
}

func axStringAttr(_ el: AXUIElement, _ attr: String) -> String? {
    var val: AnyObject?
    let err = AXUIElementCopyAttributeValue(el, attr as CFString, &val)
    guard err == .success else { return nil }
    if let s = val as? String { return s }
    if let url = val as? URL { return url.absoluteString }
    return nil
}

func collectAXText(
    _ el: AXUIElement,
    depth: Int,
    maxDepth: Int,
    visitedNodes: inout Int,
    buffer: inout [String],
    seenTexts: inout Set<String>,
    seenChars: inout Int,
    secureDetected: inout Bool
) {
    if depth > maxDepth || seenChars > 4800 || visitedNodes >= 550 { return }
    visitedNodes += 1
    let role = axStringAttr(el, kAXRoleAttribute) ?? ""
    if role == "AXSecureTextField" || (role == "AXTextField" && axStringAttr(el, "AXSubrole") == "AXSecureTextField") {
        secureDetected = true
        return
    }
    // Skip noisy window chrome (menu bars, toolbars, scrollbars, rulers) so real page/document
    // content is extracted and Apple Vision OCR can activate on canvas/Electron apps.
    if role == "AXMenuBar"
        || role == "AXMenuBarItem"
        || role == "AXMenu"
        || role == "AXToolbar"
        || role == "AXScrollBar"
        || role == "AXSplitter"
        || role == "AXGrowArea"
        || role == "AXRuler"
    {
        return
    }

    let isChromeButton = (role == "AXButton" || role == "AXPopUpButton" || role == "AXMenuButton") && depth <= 3
    if !isChromeButton {
        let isContentRole = role == "AXTextArea" || role == "AXStaticText" || role == "AXTextField" || role == "AXWebArea"
        let attrs = isContentRole
            ? [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute]
            : [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute]
        for attr in attrs {
            if seenChars > 4800 { break }
            if let rawTxt = axStringAttr(el, attr)?.trimmingCharacters(in: .whitespacesAndNewlines),
               rawTxt.count >= 2 {
                let txt = rawTxt.count > 2400 ? String(rawTxt.prefix(2400)) : rawTxt
                if seenTexts.insert(txt).inserted {
                    buffer.append(txt)
                    seenChars += txt.count
                }
                if isContentRole && attr == kAXValueAttribute && (role == "AXStaticText" || txt.count >= 40) {
                    break
                }
            }
        }
    }
    var childrenRef: AnyObject?
    if AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &childrenRef) == .success,
       let children = childrenRef as? [AXUIElement] {
        for child in children.prefix(50) {
            if seenChars > 4800 || visitedNodes >= 550 { break }
            collectAXText(
                child,
                depth: depth + 1,
                maxDepth: maxDepth,
                visitedNodes: &visitedNodes,
                buffer: &buffer,
                seenTexts: &seenTexts,
                seenChars: &seenChars,
                secureDetected: &secureDetected
            )
        }
    }
}

private let browserURLScriptsByBundleID: [String: String] = [
    "com.apple.Safari": "tell application id \"com.apple.Safari\" to if (count of documents) > 0 then return URL of front document",
    "com.kagi.kagimacOS": "tell application id \"com.kagi.kagimacOS\" to if (count of documents) > 0 then return URL of front document",
    "com.google.Chrome": "tell application id \"com.google.Chrome\" to if (count of windows) > 0 then return URL of active tab of front window",
    "org.chromium.Chromium": "tell application id \"org.chromium.Chromium\" to if (count of windows) > 0 then return URL of active tab of front window",
    "company.thebrowser.Browser": "tell application id \"company.thebrowser.Browser\" to if (count of windows) > 0 then return URL of active tab of front window",
    "company.thebrowser.dia": "tell application id \"company.thebrowser.dia\" to if (count of windows) > 0 then return URL of active tab of front window",
    "com.brave.Browser": "tell application id \"com.brave.Browser\" to if (count of windows) > 0 then return URL of active tab of front window",
    "com.microsoft.edgemac": "tell application id \"com.microsoft.edgemac\" to if (count of windows) > 0 then return URL of active tab of front window",
    "com.vivaldi.Vivaldi": "tell application id \"com.vivaldi.Vivaldi\" to if (count of windows) > 0 then return URL of active tab of front window",
    "com.operasoftware.Opera": "tell application id \"com.operasoftware.Opera\" to if (count of windows) > 0 then return URL of active tab of front window"
]

func normalizeAddressBarURL(_ raw: String, strictPrefix: Bool) -> String? {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.count < 4 || trimmed.contains(" ") || trimmed.contains("\n") {
        return nil
    }
    let low = trimmed.lowercased()
    if low.hasPrefix("https://") || low.hasPrefix("http://") {
        return trimmed
    }
    if strictPrefix {
        return nil
    }
    let hostPart = trimmed.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? trimmed
    guard hostPart.contains("."), !hostPart.hasPrefix("."), !hostPart.hasSuffix("."), !hostPart.contains("..") else {
        return nil
    }
    let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: ".-:"))
    guard hostPart.unicodeScalars.allSatisfy({ allowed.contains($0) }) else {
        return nil
    }
    return "https://" + trimmed
}

func queryBrowserURLFromAX(axWin: AXUIElement) -> String? {
    var visited = 0
    func walk(_ el: AXUIElement, depth: Int) -> String? {
        if depth > 8 || visited >= 180 { return nil }
        visited += 1
        let role = axStringAttr(el, kAXRoleAttribute) ?? ""
        if role == "AXWebArea" {
            if let rawUrl = axStringAttr(el, "AXURL"),
               let normalized = normalizeAddressBarURL(rawUrl, strictPrefix: true) {
                return normalized
            }
        } else if role == "AXTextField" || role == "AXComboBox" {
            let ident = (axStringAttr(el, "AXIdentifier") ?? "").lowercased()
            let desc = (axStringAttr(el, kAXDescriptionAttribute) ?? "").lowercased()
            let title = (axStringAttr(el, kAXTitleAttribute) ?? "").lowercased()
            let placeholder = (axStringAttr(el, "AXPlaceholderValue") ?? "").lowercased()
            let meta = ident + " " + desc + " " + title + " " + placeholder
            let isUrlBarField = ident.contains("urlbar")
                || ident.contains("address")
                || meta.contains("url")
                || meta.contains("address")
                || meta.contains("adresse")
                || meta.contains("location")
                || meta.contains("search or enter")
                || meta.contains("suchen oder adresse")
            if let val = axStringAttr(el, kAXValueAttribute),
               let normalized = normalizeAddressBarURL(val, strictPrefix: !isUrlBarField) {
                return normalized
            }
        }
        var childrenRef: AnyObject?
        if AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &childrenRef) == .success,
           let children = childrenRef as? [AXUIElement] {
            for child in children.prefix(35) {
                if visited >= 180 { break }
                if let found = walk(child, depth: depth + 1) {
                    return found
                }
            }
        }
        return nil
    }
    return walk(axWin, depth: 0)
}

func isSafariPrivateToolbarAX(_ axWin: AXUIElement) -> Bool {
    var toolbarNodes = 0
    func checkToolbarSubtree(_ el: AXUIElement, depth: Int) -> Bool {
        if depth > 4 || toolbarNodes >= 60 { return false }
        toolbarNodes += 1
        for attr in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, "AXHelp"] {
            if let txt = axStringAttr(el, attr)?.lowercased(),
               txt.contains("privates surfen") || txt.contains("private browsing") {
                return true
            }
        }
        var childrenRef: AnyObject?
        if AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &childrenRef) == .success,
           let children = childrenRef as? [AXUIElement] {
            for child in children.prefix(25) {
                if toolbarNodes >= 60 { break }
                if checkToolbarSubtree(child, depth: depth + 1) {
                    return true
                }
            }
        }
        return false
    }

    var windowScan = 0
    func findToolbar(_ el: AXUIElement, depth: Int) -> Bool {
        if depth > 3 || windowScan >= 50 { return false }
        windowScan += 1
        let role = axStringAttr(el, kAXRoleAttribute) ?? ""
        if role == "AXToolbar" {
            return checkToolbarSubtree(el, depth: 0)
        }
        var childrenRef: AnyObject?
        if AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &childrenRef) == .success,
           let children = childrenRef as? [AXUIElement] {
            for child in children.prefix(20) {
                if windowScan >= 50 { break }
                if findToolbar(child, depth: depth + 1) {
                    return true
                }
            }
        }
        return false
    }
    return findToolbar(axWin, depth: 0)
}

func detectPrivateBrowserWindow(bundleID: String, windowTitle: String, axWin: AXUIElement?) -> Bool {
    let bidLow = bundleID.lowercased()
    guard isBrowserBundleID(bidLow) else {
        return false
    }
    let lowTitle = windowTitle.lowercased()
    let unambiguousMarkers = [
        "incognito",
        "inkognito",
        "inprivate",
        "private browsing",
        "privates surfen",
        "private window",
        "privates fenster",
        "privater modus"
    ]
    if unambiguousMarkers.contains(where: { lowTitle.contains($0) }) {
        return true
    }
    if bidLow.contains("com.apple.safari"), let win = axWin {
        return isSafariPrivateToolbarAX(win)
    }
    return false
}

func queryBrowserURL(bundleID: String, appName _: String, axWin: AXUIElement?, osaTimeoutMs: Int = 750) -> String? {
    let bidLow = bundleID.lowercased()
    guard isBrowserBundleID(bidLow) else {
        return nil
    }
    if let script = browserURLScriptsByBundleID[bundleID] {
        let s = runOsaWithTimeout(script, timeoutMs: osaTimeoutMs)
        if !s.isEmpty {
            return s
        }
    }
    if let win = axWin {
        return queryBrowserURLFromAX(axWin: win)
    }
    return nil
}

func frontmostCGWindowTitle(for pid: pid_t) -> String {
    guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
        return ""
    }
    var bestTitle = ""
    var bestArea: Double = 0.0
    for win in list {
        let ownerPid = (win[kCGWindowOwnerPID as String] as? Int32) ?? 0
        let layer = (win[kCGWindowLayer as String] as? Int) ?? 0
        if ownerPid != pid || layer != 0 { continue }
        let name = (win[kCGWindowName as String] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if name.isEmpty { continue }
        let bounds = win[kCGWindowBounds as String] as? [String: Any]
        let w = (bounds?["Width"] as? Double) ?? 0.0
        let h = (bounds?["Height"] as? Double) ?? 0.0
        let area = w * h
        if area >= bestArea {
            bestArea = area
            bestTitle = name
        }
    }
    return bestTitle
}

/// Computes actual seconds since last human input (mouse, keyboard, scroll, modifier).
/// NOTE: Never use `CGEventType.null` here — `kCGEventNull` (0) is NOT `kCGAnyInputEventType`,
/// so macOS returns system uptime since boot, permanently stalling ambient context capture!
func computeUserIdleSeconds() -> Int {
    let inputEvents: [CGEventType] = [
        .mouseMoved,
        .leftMouseDown,
        .rightMouseDown,
        .keyDown,
        .scrollWheel,
        .flagsChanged
    ]
    var minIdle = Double.greatestFiniteMagnitude
    for ev in inputEvents {
        let secs = CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: ev)
        if secs.isFinite && secs >= 0.0 && secs < minIdle {
            minIdle = secs
        }
    }
    if !minIdle.isFinite || minIdle > 86_400 {
        return 0
    }
    return Int(minIdle)
}

func isAccessibilityGranted() -> Bool {
    if AXIsProcessTrusted() {
        return true
    }
    let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: false] as CFDictionary
    if AXIsProcessTrustedWithOptions(options) {
        return true
    }
    if CGPreflightPostEventAccess() {
        return true
    }
    let systemWide = AXUIElementCreateSystemWide()
    var focusedRef: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(systemWide, kAXFocusedApplicationAttribute as CFString, &focusedRef)
    if err == .success && focusedRef != nil {
        return true
    }
    return false
}

func handlePermissions() {
    let ax = isAccessibilityGranted()
    let sck = CGPreflightScreenCaptureAccess()
    let mic = AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
    let calStatus = EKEventStore.authorizationStatus(for: .event)
    let cal: Bool
    if #available(macOS 14.0, *) {
        cal = (calStatus == .fullAccess || calStatus == .authorized)
    } else {
        cal = (calStatus == .authorized)
    }
    let idleSecs = computeUserIdleSeconds()
    let sessionDict = CGSessionCopyCurrentDictionary() as? [String: Any]
    let screenLocked = (sessionDict?["CGSSessionScreenIsLocked"] as? Bool) ?? false

    let payload: [String: Any] = [
        "platform": "macos",
        "screen_capture_granted": sck,
        "microphone_granted": mic,
        "accessibility_granted": ax,
        "calendar_granted": cal,
        "system_audio_granted": jsonNullable(systemAudioRecordingAllowed()),
        "idle_seconds": idleSecs,
        "screen_locked": screenLocked
    ]
    JSONOut.emit(payload)
}

func handleOpenSettings(_ kind: String) {
    let urlStr: String
    switch kind {
    case "screen":
        urlStr = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    case "microphone":
        urlStr = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
    case "accessibility":
        if ProcessInfo.processInfo.isOperatingSystemAtLeast(
            OperatingSystemVersion(majorVersion: 27, minorVersion: 3, patchVersion: 0)
        ) {
            urlStr = "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension"
        } else {
            urlStr = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
    case "calendar":
        urlStr = "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
    default:
        urlStr = "x-apple.systempreferences:com.apple.preference.security?Privacy"
    }
    if let url = URL(string: urlStr) {
        NSWorkspace.shared.open(url)
    }
    JSONOut.emit(["opened": urlStr])
}

func handleRequestPermission(_ kind: String) {
    switch kind {
    case "screen":
        _ = CGRequestScreenCaptureAccess()
        handleOpenSettings("screen")
    case "accessibility":
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(opts)
    case "microphone":
        let sem = DispatchSemaphore(value: 0)
        AVCaptureDevice.requestAccess(for: .audio) { _ in sem.signal() }
        _ = sem.wait(timeout: .now() + 10)
    case "calendar":
        let store = EKEventStore()
        let sem = DispatchSemaphore(value: 0)
        if #available(macOS 14.0, *) {
            store.requestFullAccessToEvents { _, _ in sem.signal() }
        } else {
            store.requestAccess(to: .event) { _, _ in sem.signal() }
        }
        _ = sem.wait(timeout: .now() + 10)
    default:
        handleOpenSettings(kind)
    }
    handlePermissions()
}

func isChromiumOrElectronApp(bundleID: String, appName: String) -> Bool {
    let bid = bundleID.lowercased()
    let name = appName.lowercased()
    if bid.contains(".app.") || name.contains("(pwa)") {
        return true
    }
    let prefixes = [
        "com.microsoft.edgemac",
        "com.google.chrome",
        "com.brave.browser",
        "company.thebrowser",
        "org.chromium",
        "com.vivaldi",
        "com.operasoftware",
        "com.microsoft.teams",
        "com.tinyspeck.slackmacgap",
        "com.superhuman",
        "com.hnc.discord",
        "notion.id",
        "com.linear",
    ]
    return prefixes.contains { bid.hasPrefix($0) }
}

/// Electron apps (Claude, VS Code, Slack, ...) expose their text fields only after
/// `AXManualAccessibility` is set, whatever their bundle ID is.
func needsManualAccessibility(_ app: NSRunningApplication, bundleID: String, appName: String) -> Bool {
    if isChromiumOrElectronApp(bundleID: bundleID, appName: appName) { return true }
    guard let bundle = app.bundleURL else { return false }
    let framework = bundle.appendingPathComponent("Contents/Frameworks/Electron Framework.framework")
    return FileManager.default.fileExists(atPath: framework.path)
}

/// `NSWorkspace.frontmostApplication` only changes while the main run loop runs. The
/// `dictation-daemon` blocks its main thread, so drain the pending updates before reading it.
func freshFrontmostApplication() -> NSRunningApplication? {
    _ = NSWorkspace.shared.frontmostApplication
    if Thread.isMainThread {
        let deadline = Date(timeIntervalSinceNow: 0.008)
        while Date() < deadline, RunLoop.main.run(mode: .default, before: deadline) {}
    }
    return NSWorkspace.shared.frontmostApplication
}

/// Text of a focused field: `AXValue`, or the parameterized text API for editors without it.
func focusedFieldText(_ el: AXUIElement) -> String? {
    if let value = axStringAttr(el, kAXValueAttribute) { return value }
    var countRef: AnyObject?
    guard AXUIElementCopyAttributeValue(el, kAXNumberOfCharactersAttribute as CFString, &countRef) == .success,
          let count = (countRef as? NSNumber)?.intValue, count > 0
    else { return nil }
    var range = CFRange(location: 0, length: min(count, 200_000))
    guard let rangeValue = AXValueCreate(.cfRange, &range) else { return nil }
    var textRef: AnyObject?
    guard AXUIElementCopyParameterizedAttributeValue(
        el, kAXStringForRangeParameterizedAttribute as CFString, rangeValue, &textRef
    ) == .success else { return nil }
    return textRef as? String
}

func handleActiveWindow() {
    guard let front = NSWorkspace.shared.frontmostApplication else {
        JSONOut.emit(["app_name": "macOS", "app_bundle_id": "unknown", "window_title": ""])
        return
    }
    let bundleID = front.bundleIdentifier ?? "unknown"
    let appName = front.localizedName ?? "macOS App"
    let pid = front.processIdentifier

    var windowTitle = ""
    var secureFocused = false
    var textChunks: [String] = []
    var seenTexts = Set<String>()
    var seenChars = 0
    var axWin: AXUIElement? = nil

    if isAccessibilityGranted() {
        let appEl = AXUIElementCreateApplication(pid)
        if isChromiumOrElectronApp(bundleID: bundleID, appName: appName) {
            _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
        }
        var focusedElRef: AnyObject?
        if AXUIElementCopyAttributeValue(appEl, kAXFocusedUIElementAttribute as CFString, &focusedElRef) == .success,
           let focEl = focusedElRef {
            let axFoc = focEl as! AXUIElement
            let focRole = axStringAttr(axFoc, kAXRoleAttribute) ?? ""
            if focRole == "AXSecureTextField" || (focRole == "AXTextField" && axStringAttr(axFoc, "AXSubrole") == "AXSecureTextField") {
                secureFocused = true
            } else if let focVal = axStringAttr(axFoc, kAXValueAttribute)?.trimmingCharacters(in: .whitespacesAndNewlines),
                      focVal.count >= 2 {
                let capped = focVal.count > 2400 ? String(focVal.prefix(2400)) : focVal
                if seenTexts.insert(capped).inserted {
                    textChunks.append(capped)
                    seenChars += capped.count
                }
            }
        }
        var focusedWinRef: AnyObject?
        if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRef) == .success,
           let winEl = focusedWinRef {
            let win = winEl as! AXUIElement
            axWin = win
            windowTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
            var visitedNodes = 0
            collectAXText(
                win,
                depth: 0,
                maxDepth: 12,
                visitedNodes: &visitedNodes,
                buffer: &textChunks,
                seenTexts: &seenTexts,
                seenChars: &seenChars,
                secureDetected: &secureFocused
            )
        }
    }

    if windowTitle.isEmpty {
        windowTitle = frontmostCGWindowTitle(for: pid)
    }

    let lowTitle = windowTitle.lowercased()
    let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: axWin)
    let browserURL = isPrivate ? nil : queryBrowserURL(bundleID: bundleID, appName: appName, axWin: axWin)

    var activeSpeaker: String? = nil
    var presenter: String? = nil
    let joinedText = textChunks.joined(separator: " · ")

    if lowTitle.contains("zoom") || lowTitle.contains("meet") || lowTitle.contains("teams") {
        for chunk in textChunks {
            if chunk.lowercased().contains("is presenting") || chunk.lowercased().contains("präsentiert") {
                presenter = chunk
            } else if chunk.lowercased().contains("speaking:") || chunk.lowercased().contains("spricht") {
                activeSpeaker = chunk
                    .replacingOccurrences(of: "Speaking:", with: "")
                    .replacingOccurrences(of: "spricht", with: "")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
    }

    let payload: [String: Any] = [
        "window_id": Int(pid),
        "app_bundle_id": bundleID,
        "app_name": appName,
        "window_title": windowTitle,
        "browser_url": jsonNullable(browserURL),
        "visible_text": secureFocused || isPrivate ? "" : (joinedText.isEmpty ? "" : joinedText),
        "is_private_browsing": isPrivate,
        "is_secure_field_focused": secureFocused,
        "detected_screen_share_presenter": jsonNullable(presenter),
        "detected_active_speaker_tile": jsonNullable(activeSpeaker)
    ]
    JSONOut.emit(payload)
}

func axSelectedTextRange(_ el: AXUIElement) -> CFRange? {
    var rangeVal: AnyObject?
    guard AXUIElementCopyAttributeValue(el, kAXSelectedTextRangeAttribute as CFString, &rangeVal) == .success,
          let rangeRef = rangeVal,
          CFGetTypeID(rangeRef) == AXValueGetTypeID()
    else {
        return nil
    }
    var cfRange = CFRange(location: 0, length: 0)
    guard AXValueGetValue(rangeRef as! AXValue, .cfRange, &cfRange) else {
        return nil
    }
    return cfRange
}

func safeUTF16Prefix(_ text: String, maxUnits: Int) -> String {
    guard maxUnits > 0 else { return "" }
    let ns = text as NSString
    let totalLen = ns.length
    guard totalLen > 0 else { return "" }
    if totalLen <= maxUnits {
        return text
    }
    let seq = ns.rangeOfComposedCharacterSequence(at: maxUnits)
    let cut = seq.location < maxUnits ? seq.location : maxUnits
    return cut > 0 ? ns.substring(with: NSRange(location: 0, length: cut)) : ""
}

/// Safely slices cursor-adjacent UTF-16 windows (`before`: up to 300 units, `selected`: up to 200 units,
/// `after`: up to 200 units) aligned to `NSString.rangeOfComposedCharacterSequence(at:)` boundaries
/// so surrogate pairs (emoji) and combining marks are never split mid-sequence.
func sliceUTF16CursorWindow(_ text: String, location: Int, length: Int) -> (before: String, selected: String, after: String) {
    let ns = text as NSString
    let totalLen = ns.length
    guard totalLen > 0 else {
        return ("", "", "")
    }

    let clampedLoc = max(0, min(location, totalLen))
    let remaining = totalLen - clampedLoc
    let clampedLen = max(0, min(length, remaining))

    let safeLoc: Int
    if clampedLoc > 0 && clampedLoc < totalLen {
        let seq = ns.rangeOfComposedCharacterSequence(at: clampedLoc)
        safeLoc = seq.location
    } else {
        safeLoc = clampedLoc
    }

    let rawSelEnd = clampedLoc + clampedLen
    let safeSelEnd: Int
    if clampedLen == 0 {
        safeSelEnd = safeLoc
    } else if rawSelEnd > 0 && rawSelEnd < totalLen {
        let seq = ns.rangeOfComposedCharacterSequence(at: rawSelEnd)
        safeSelEnd = seq.location < rawSelEnd ? min(totalLen, seq.location + seq.length) : rawSelEnd
    } else {
        safeSelEnd = max(safeLoc, min(rawSelEnd, totalLen))
    }

    let before: String
    if safeLoc > 0 {
        let rawStart = max(0, safeLoc - 300)
        let start: Int
        if rawStart > 0 {
            let seq = ns.rangeOfComposedCharacterSequence(at: rawStart)
            start = seq.location < rawStart ? min(safeLoc, seq.location + seq.length) : rawStart
        } else {
            start = 0
        }
        before = start < safeLoc ? ns.substring(with: NSRange(location: start, length: safeLoc - start)) : ""
    } else {
        before = ""
    }

    let selected: String
    if safeSelEnd > safeLoc {
        let rawCapEnd = min(safeSelEnd, safeLoc + 200)
        let capEnd: Int
        if rawCapEnd < safeSelEnd && rawCapEnd < totalLen {
            let seq = ns.rangeOfComposedCharacterSequence(at: rawCapEnd)
            capEnd = seq.location < rawCapEnd ? max(safeLoc, seq.location) : rawCapEnd
        } else {
            capEnd = rawCapEnd
        }
        selected = capEnd > safeLoc ? ns.substring(with: NSRange(location: safeLoc, length: capEnd - safeLoc)) : ""
    } else {
        selected = ""
    }

    let after: String
    if safeSelEnd < totalLen {
        let rawEnd = min(totalLen, safeSelEnd + 200)
        let end: Int
        if rawEnd < totalLen {
            let seq = ns.rangeOfComposedCharacterSequence(at: rawEnd)
            end = seq.location < rawEnd ? max(safeSelEnd, seq.location) : rawEnd
        } else {
            end = totalLen
        }
        after = end > safeSelEnd ? ns.substring(with: NSRange(location: safeSelEnd, length: end - safeSelEnd)) : ""
    } else {
        after = ""
    }

    return (before, selected, after)
}

func collectShallowContextSnippet(
    _ win: AXUIElement,
    maxDepth: Int = 4,
    maxNodes: Int = 60,
    maxChars: Int = 1200
) -> String {
    var visitedNodes = 0
    var seenChars = 0
    var buffer: [String] = []
    var seenTexts = Set<String>()

    func walk(_ el: AXUIElement, depth: Int) {
        if depth > maxDepth || visitedNodes >= maxNodes || seenChars >= maxChars {
            return
        }
        visitedNodes += 1
        let role = axStringAttr(el, kAXRoleAttribute) ?? ""
        let subrole = axStringAttr(el, "AXSubrole") ?? ""
        if role == "AXSecureTextField" || subrole == "AXSecureTextField" {
            return
        }
        if role == "AXMenuBar"
            || role == "AXMenuBarItem"
            || role == "AXMenu"
            || role == "AXToolbar"
            || role == "AXScrollBar"
            || role == "AXSplitter"
            || role == "AXGrowArea"
            || role == "AXRuler"
        {
            return
        }

        let isChromeButton = (role == "AXButton" || role == "AXPopUpButton" || role == "AXMenuButton") && depth <= 2
        if !isChromeButton {
            let attrs = (role == "AXStaticText" || role == "AXTextField" || role == "AXComboBox" || role == "AXTextArea")
                ? [kAXValueAttribute, kAXTitleAttribute, kAXDescriptionAttribute]
                : [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute]
            for attr in attrs {
                let remaining = maxChars - seenChars
                if remaining < 2 { break }
                if let rawTxt = axStringAttr(el, attr)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   rawTxt.count >= 2 {
                    let perNodeCap = min(240, remaining)
                    let txt = rawTxt.count > perNodeCap ? String(rawTxt.prefix(perNodeCap)) : rawTxt
                    if seenTexts.insert(txt).inserted {
                        buffer.append(txt)
                        seenChars += txt.count
                    }
                    if attr == kAXValueAttribute && (role == "AXStaticText" || txt.count >= 40) {
                        break
                    }
                }
            }
        }

        var childrenRef: AnyObject?
        if AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &childrenRef) == .success,
           let children = childrenRef as? [AXUIElement] {
            for child in children.prefix(25) {
                if visitedNodes >= maxNodes || seenChars >= maxChars { break }
                walk(child, depth: depth + 1)
            }
        }
    }

    walk(win, depth: 0)
    let joined = buffer.joined(separator: " · ")
    return joined.count > maxChars ? String(joined.prefix(maxChars)) : joined
}

func handleObserveDictationContext(targetPid: Int32?) {
    var targetApp: NSRunningApplication? = nil
    if let reqPid = targetPid, reqPid > 0,
       let app = NSRunningApplication(processIdentifier: reqPid),
       !app.isTerminated {
        targetApp = app
    }
    if targetApp == nil {
        targetApp = NSWorkspace.shared.frontmostApplication
    }
    guard let front = targetApp else {
        let payload: [String: Any] = [
            "pid": 0,
            "app_bundle_id": "unknown",
            "app_name": "macOS",
            "window_title": "",
            "browser_url": NSNull(),
            "field_role": "",
            "field_subrole": "",
            "is_single_line": false,
            "is_secure_field": false,
            "is_private_browsing": false,
            "text_before_cursor": "",
            "text_after_cursor": "",
            "selected_text": "",
            "surrounding_snippet": ""
        ]
        JSONOut.emit(payload)
        return
    }

    let pid = front.processIdentifier
    let bundleID = front.bundleIdentifier ?? "unknown"
    let appName = front.localizedName ?? "macOS App"

    if !isAccessibilityGranted() {
        let windowTitle = frontmostCGWindowTitle(for: pid)
        let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: nil)
        let payload: [String: Any] = [
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": NSNull(),
            "field_role": "",
            "field_subrole": "",
            "is_single_line": false,
            "is_secure_field": false,
            "is_private_browsing": isPrivate,
            "text_before_cursor": "",
            "text_after_cursor": "",
            "selected_text": "",
            "surrounding_snippet": ""
        ]
        JSONOut.emit(payload)
        return
    }

    let appEl = AXUIElementCreateApplication(pid)
    if needsManualAccessibility(front, bundleID: bundleID, appName: appName) {
        _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    }

    var fieldRole = ""
    var fieldSubrole = ""
    var isSingleLine = false
    var isSecureField = false
    var focusedAxEl: AXUIElement? = nil

    var focusedElRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, kAXFocusedUIElementAttribute as CFString, &focusedElRef) == .success,
       let focObj = focusedElRef,
       CFGetTypeID(focObj) == AXUIElementGetTypeID() {
        let axFoc = focObj as! AXUIElement
        focusedAxEl = axFoc
        fieldRole = axStringAttr(axFoc, kAXRoleAttribute) ?? ""
        fieldSubrole = axStringAttr(axFoc, "AXSubrole") ?? ""
        if fieldRole == "AXSecureTextField" || fieldSubrole == "AXSecureTextField" {
            isSecureField = true
        }
        isSingleLine = (fieldRole == "AXTextField"
            || fieldRole == "AXSearchField"
            || fieldRole == "AXComboBox"
            || fieldSubrole == "AXSearchField")
    }

    if isSecureField {
        let windowTitle = frontmostCGWindowTitle(for: pid)
        let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: nil)
        let payload: [String: Any] = [
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": NSNull(),
            "field_role": fieldRole,
            "field_subrole": fieldSubrole,
            "is_single_line": isSingleLine,
            "is_secure_field": true,
            "is_private_browsing": isPrivate,
            "text_before_cursor": "",
            "text_after_cursor": "",
            "selected_text": "",
            "surrounding_snippet": ""
        ]
        JSONOut.emit(payload)
        return
    }

    var axWin: AXUIElement? = nil
    var windowTitle = ""
    var focusedWinRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRef) == .success,
       let winObj = focusedWinRef,
       CFGetTypeID(winObj) == AXUIElementGetTypeID() {
        let win = winObj as! AXUIElement
        axWin = win
        windowTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
    }
    if axWin == nil {
        var mainWinRef: AnyObject?
        if AXUIElementCopyAttributeValue(appEl, kAXMainWindowAttribute as CFString, &mainWinRef) == .success,
           let winObj = mainWinRef,
           CFGetTypeID(winObj) == AXUIElementGetTypeID() {
            let win = winObj as! AXUIElement
            axWin = win
            windowTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
        }
    }
    if windowTitle.isEmpty {
        windowTitle = frontmostCGWindowTitle(for: pid)
    }

    let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: axWin)
    if isPrivate {
        let payload: [String: Any] = [
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": NSNull(),
            "field_role": fieldRole,
            "field_subrole": fieldSubrole,
            "is_single_line": isSingleLine,
            "is_secure_field": false,
            "is_private_browsing": true,
            "text_before_cursor": "",
            "text_after_cursor": "",
            "selected_text": "",
            "surrounding_snippet": ""
        ]
        JSONOut.emit(payload)
        return
    }

    var textBeforeCursor = ""
    var textAfterCursor = ""
    var selectedText = ""
    if let axFoc = focusedAxEl {
        if let fieldValue = focusedFieldText(axFoc), !fieldValue.isEmpty {
            if let cfRange = axSelectedTextRange(axFoc), cfRange.location >= 0 {
                let sliced = sliceUTF16CursorWindow(
                    fieldValue,
                    location: cfRange.location,
                    length: max(0, cfRange.length)
                )
                textBeforeCursor = sliced.before
                selectedText = sliced.selected
                textAfterCursor = sliced.after
            } else {
                let nsLen = (fieldValue as NSString).length
                let sliced = sliceUTF16CursorWindow(fieldValue, location: nsLen, length: 0)
                textBeforeCursor = sliced.before
            }
        }
        if selectedText.isEmpty,
           let rawSel = axStringAttr(axFoc, kAXSelectedTextAttribute),
           !rawSel.isEmpty {
            selectedText = safeUTF16Prefix(rawSel, maxUnits: 200)
        }
    }

    let browserURL = queryBrowserURL(bundleID: bundleID, appName: appName, axWin: axWin, osaTimeoutMs: 250)
    let surroundingSnippet = axWin.map {
        collectShallowContextSnippet($0, maxDepth: 4, maxNodes: 60, maxChars: 1200)
    } ?? ""

    let payload: [String: Any] = [
        "pid": Int(pid),
        "app_bundle_id": bundleID,
        "app_name": appName,
        "window_title": windowTitle,
        "browser_url": jsonNullable(browserURL),
        "field_role": fieldRole,
        "field_subrole": fieldSubrole,
        "is_single_line": isSingleLine,
        "is_secure_field": false,
        "is_private_browsing": false,
        "text_before_cursor": textBeforeCursor,
        "text_after_cursor": textAfterCursor,
        "selected_text": selectedText,
        "surrounding_snippet": surroundingSnippet
    ]
    JSONOut.emit(payload)
}

func axBoundsForRange(_ el: AXUIElement, location: Int, length: Int) -> CGRect? {
    var range = CFRange(location: location, length: length)
    guard let rangeValue = AXValueCreate(.cfRange, &range) else { return nil }
    var boundsRef: AnyObject?
    guard AXUIElementCopyParameterizedAttributeValue(
        el, kAXBoundsForRangeParameterizedAttribute as CFString, rangeValue, &boundsRef
    ) == .success,
        let ref = boundsRef,
        CFGetTypeID(ref) == AXValueGetTypeID()
    else { return nil }
    var rect = CGRect.zero
    guard AXValueGetValue(ref as! AXValue, .cgRect, &rect) else { return nil }
    return rect
}

/// Screen position of the text cursor (global points, origin top left), or the field's frame.
/// Some apps answer an empty range with a zero or misplaced rectangle, so the character before
/// the cursor is tried too and every answer has to lie within the field.
func textCursorRect(_ el: AXUIElement, caret: Int?) -> CGRect? {
    let field = axFrame(el)
    if let caret = caret {
        var ranges = [(caret, 0)]
        if caret > 0 { ranges.append((caret - 1, 1)) }
        for (location, length) in ranges {
            guard let rect = axBoundsForRange(el, location: location, length: length),
                  rect.height > 4, rect.height < 200
            else { continue }
            if let field = field, !field.insetBy(dx: -8, dy: -8).contains(CGPoint(x: rect.midX, y: rect.midY)) {
                continue
            }
            return rect
        }
    }
    return field
}

func handleReadFocusedText(expectedPid: Int32) {
    guard let front = NSWorkspace.shared.frontmostApplication else {
        let payload: [String: Any] = [
            "ok": false,
            "focus_changed": true,
            "is_secure_field": false,
            "is_private_browsing": false,
            "pid": 0,
            "app_bundle_id": "",
            "app_name": "",
            "window_title": "",
            "browser_url": NSNull(),
            "field_role": "",
            "text": "",
            "cursor_offset": NSNull()
        ]
        JSONOut.emit(payload)
        return
    }

    let pid = front.processIdentifier
    let bundleID = front.bundleIdentifier ?? "unknown"
    let appName = front.localizedName ?? "macOS App"

    if expectedPid <= 0 || pid != expectedPid {
        let payload: [String: Any] = [
            "ok": false,
            "focus_changed": true,
            "is_secure_field": false,
            "is_private_browsing": false,
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": "",
            "browser_url": NSNull(),
            "field_role": "",
            "text": "",
            "cursor_offset": NSNull()
        ]
        JSONOut.emit(payload)
        return
    }

    if !isAccessibilityGranted() {
        let windowTitle = frontmostCGWindowTitle(for: pid)
        let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: nil)
        let payload: [String: Any] = [
            "ok": false,
            "focus_changed": false,
            "is_secure_field": false,
            "is_private_browsing": isPrivate,
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": NSNull(),
            "field_role": "",
            "text": "",
            "cursor_offset": NSNull()
        ]
        JSONOut.emit(payload)
        return
    }

    let appEl = AXUIElementCreateApplication(pid)
    if needsManualAccessibility(front, bundleID: bundleID, appName: appName) {
        _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    }

    var fieldRole = ""
    var fieldSubrole = ""
    var isSecureField = false
    var focusedAxEl: AXUIElement? = nil

    var focusedElRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, kAXFocusedUIElementAttribute as CFString, &focusedElRef) == .success,
       let focObj = focusedElRef,
       CFGetTypeID(focObj) == AXUIElementGetTypeID() {
        let axFoc = focObj as! AXUIElement
        focusedAxEl = axFoc
        fieldRole = axStringAttr(axFoc, kAXRoleAttribute) ?? ""
        fieldSubrole = axStringAttr(axFoc, "AXSubrole") ?? ""
        if fieldRole == "AXSecureTextField" || fieldSubrole == "AXSecureTextField" {
            isSecureField = true
        }
    }

    var axWin: AXUIElement? = nil
    var windowTitle = ""
    var focusedWinRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRef) == .success,
       let winObj = focusedWinRef,
       CFGetTypeID(winObj) == AXUIElementGetTypeID() {
        let win = winObj as! AXUIElement
        axWin = win
        windowTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
    }
    if windowTitle.isEmpty {
        windowTitle = frontmostCGWindowTitle(for: pid)
    }

    let isPrivate = detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: axWin)
    if isSecureField || isPrivate {
        let payload: [String: Any] = [
            "ok": false,
            "focus_changed": false,
            "is_secure_field": isSecureField,
            "is_private_browsing": isPrivate,
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": NSNull(),
            "field_role": fieldRole,
            "text": "",
            "cursor_offset": NSNull()
        ]
        JSONOut.emit(payload)
        return
    }

    let browserURL = queryBrowserURL(bundleID: bundleID, appName: appName, axWin: axWin, osaTimeoutMs: 250)
    guard let axFoc = focusedAxEl,
          let rawVal = focusedFieldText(axFoc)
    else {
        let payload: [String: Any] = [
            "ok": false,
            "focus_changed": false,
            "is_secure_field": false,
            "is_private_browsing": false,
            "pid": Int(pid),
            "app_bundle_id": bundleID,
            "app_name": appName,
            "window_title": windowTitle,
            "browser_url": jsonNullable(browserURL),
            "field_role": fieldRole,
            "text": "",
            "cursor_offset": NSNull()
        ]
        JSONOut.emit(payload)
        return
    }

    // In long documents keep the 8000 units around the caret, not the beginning.
    let ns = rawVal as NSString
    let caret = axSelectedTextRange(axFoc).flatMap { range in
        range.location >= 0 && range.location <= ns.length ? range.location : nil
    }
    var window = NSRange(location: 0, length: ns.length)
    if ns.length > 8000 {
        let start = min(max(0, (caret ?? 0) - 4000), ns.length - 8000)
        window = ns.rangeOfComposedCharacterSequences(for: NSRange(location: start, length: 8000))
    }
    let cappedText = ns.substring(with: window)
    let cursorOffset = caret.map { $0 - window.location }
    let anchor: [String: Double]? = textCursorRect(axFoc, caret: caret).map { rect in
        [
            "x": Double(rect.minX),
            "y": Double(rect.minY),
            "width": Double(rect.width),
            "height": Double(rect.height)
        ]
    }

    let payload: [String: Any] = [
        "ok": true,
        "focus_changed": false,
        "is_secure_field": false,
        "is_private_browsing": false,
        "pid": Int(pid),
        "app_bundle_id": bundleID,
        "app_name": appName,
        "window_title": windowTitle,
        "browser_url": jsonNullable(browserURL),
        "field_role": fieldRole,
        "text": cappedText,
        "cursor_offset": jsonNullable(cursorOffset),
        "anchor": jsonNullable(anchor)
    ]
    JSONOut.emit(payload)
}

/// Emits the complete selection of the focused field (up to 8000 UTF-16 units) while
/// `expectedPid` is the frontmost app. `selected_text` stays empty whenever the field, its role
/// or its privacy state cannot be read, so the caller never edits on incomplete information.
func handleReadSelection(expectedPid: Int32) {
    let front = NSWorkspace.shared.frontmostApplication
    var payload: [String: Any] = [
        "pid": Int(front?.processIdentifier ?? 0),
        "app_bundle_id": front?.bundleIdentifier ?? "",
        "app_name": front?.localizedName ?? "",
        "window_title": "",
        "browser_url": NSNull(),
        "is_secure_field": false,
        "is_private_browsing": false,
        "selected_text": "",
        "truncated": false
    ]
    guard expectedPid > 0,
          let app = front,
          app.processIdentifier == expectedPid,
          isAccessibilityGranted()
    else {
        JSONOut.emit(payload)
        return
    }
    let bundleID = app.bundleIdentifier ?? "unknown"
    let appName = app.localizedName ?? "macOS App"

    let appEl = AXUIElementCreateApplication(expectedPid)
    if needsManualAccessibility(app, bundleID: bundleID, appName: appName) {
        _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    }

    var focusedElRef: AnyObject?
    guard AXUIElementCopyAttributeValue(appEl, kAXFocusedUIElementAttribute as CFString, &focusedElRef) == .success,
          let focObj = focusedElRef,
          CFGetTypeID(focObj) == AXUIElementGetTypeID()
    else {
        JSONOut.emit(payload)
        return
    }
    let field = focObj as! AXUIElement
    guard let role = axStringAttr(field, kAXRoleAttribute), !role.isEmpty else {
        JSONOut.emit(payload)
        return
    }
    if role == "AXSecureTextField" || axStringAttr(field, "AXSubrole") == "AXSecureTextField" {
        payload["is_secure_field"] = true
        JSONOut.emit(payload)
        return
    }

    var axWin: AXUIElement? = nil
    var windowTitle = ""
    var focusedWinRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRef) == .success,
       let winObj = focusedWinRef,
       CFGetTypeID(winObj) == AXUIElementGetTypeID() {
        let win = winObj as! AXUIElement
        axWin = win
        windowTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
    }
    if windowTitle.isEmpty {
        windowTitle = frontmostCGWindowTitle(for: expectedPid)
    }
    payload["window_title"] = windowTitle
    if isBrowserBundleID(bundleID.lowercased()) && axWin == nil {
        // Safari shows a private window only in its toolbar: without the window it stays unknown.
        JSONOut.emit(payload)
        return
    }
    if detectPrivateBrowserWindow(bundleID: bundleID, windowTitle: windowTitle, axWin: axWin) {
        payload["is_private_browsing"] = true
        JSONOut.emit(payload)
        return
    }

    var selected = axStringAttr(field, kAXSelectedTextAttribute) ?? ""
    if selected.isEmpty,
       let range = axSelectedTextRange(field), range.location >= 0, range.length > 0,
       let value = focusedFieldText(field) {
        let ns = value as NSString
        if range.location <= ns.length, range.length <= ns.length - range.location {
            selected = ns.substring(with: NSRange(location: range.location, length: range.length))
        }
    }
    if !selected.isEmpty {
        payload["browser_url"] = jsonNullable(
            queryBrowserURL(bundleID: bundleID, appName: appName, axWin: axWin, osaTimeoutMs: 250)
        )
        payload["truncated"] = (selected as NSString).length > 8000
        payload["selected_text"] = safeUTF16Prefix(selected, maxUnits: 8000)
    }
    JSONOut.emit(payload)
}

func runOsaWithTimeout(_ script: String, timeoutMs: Int = 1200) -> String {
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
    proc.arguments = ["-e", script]
    let pipe = Pipe()
    proc.standardOutput = pipe
    proc.standardError = FileHandle.nullDevice
    let sem = DispatchSemaphore(value: 0)
    proc.terminationHandler = { _ in sem.signal() }
    do {
        try proc.run()
    } catch {
        return ""
    }
    var stdoutData = Data()
    let readGroup = DispatchGroup()
    readGroup.enter()
    DispatchQueue.global(qos: .utility).async {
        stdoutData = pipe.fileHandleForReading.readDataToEndOfFile()
        readGroup.leave()
    }
    if sem.wait(timeout: .now() + .milliseconds(timeoutMs)) == .timedOut {
        if proc.isRunning {
            proc.terminate()
        }
        try? pipe.fileHandleForReading.close()
        _ = readGroup.wait(timeout: .now() + .milliseconds(100))
        return ""
    }
    _ = readGroup.wait(timeout: .now() + .milliseconds(250))
    return String(data: stdoutData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
}

/// Scans currently visible (active) tabs of running browsers to identify windows displaying
/// Microsoft Teams Web, Google Meet, Zoom Web, Whereby, or Jitsi — even if the browser window
/// title only shows the custom meeting name without the string "Microsoft Teams".
func findActiveBrowserMeetingTabs(onlyBundles: Set<String>? = nil) -> [(bundleID: String, tabTitle: String, url: String)] {
    let runningBundles = Set(NSWorkspace.shared.runningApplications.compactMap { $0.bundleIdentifier })
    var results: [(bundleID: String, tabTitle: String, url: String)] = []

    let chromiumBundles: [(String, String)] = [
        ("com.google.Chrome", "Google Chrome"),
        ("company.thebrowser.Browser", "Arc"),
        ("company.thebrowser.dia", "Dia"),
        ("com.microsoft.edgemac", "Microsoft Edge"),
        ("com.brave.Browser", "Brave Browser"),
        ("com.vivaldi.Vivaldi", "Vivaldi"),
        ("org.chromium.Chromium", "Chromium"),
        ("com.operasoftware.Opera", "Opera")
    ]

    for (bid, appName) in chromiumBundles {
        if !runningBundles.contains(bid) { continue }
        if let filter = onlyBundles, !filter.contains(bid.lowercased()) { continue }
        let script = """
        tell application "\(appName)"
            set outLines to ""
            repeat with w in windows
                try
                    set t to active tab of w
                    set u to URL of t
                    if u contains "teams.microsoft" or u contains "teams.live" or u contains "teams.cloud.microsoft" or u contains "meet.google.com/" or u contains "zoom.us/j/" or u contains "zoom.us/wc/" or u contains "whereby.com" or u contains "meet.jit.si" then
                        set outLines to outLines & (title of t) & "|||" & u & linefeed
                    end if
                end try
            end repeat
            return outLines
        end tell
        """
        let res = runOsaWithTimeout(script, timeoutMs: 350)
        if !res.isEmpty {
            for line in res.components(separatedBy: .newlines) where !line.isEmpty {
                let parts = line.components(separatedBy: "|||")
                let tabTitle = parts.first ?? ""
                let tabUrl = parts.count > 1 ? parts[1] : ""
                results.append((bundleID: bid, tabTitle: tabTitle, url: tabUrl))
            }
        }
    }

    if runningBundles.contains("com.apple.Safari")
        && (onlyBundles == nil || onlyBundles!.contains("com.apple.safari"))
    {
        let script = """
        tell application "Safari"
            set outLines to ""
            repeat with w in windows
                try
                    set t to current tab of w
                    set u to URL of t
                    if u contains "teams.microsoft" or u contains "teams.live" or u contains "teams.cloud.microsoft" or u contains "meet.google.com/" or u contains "zoom.us/j/" or u contains "zoom.us/wc/" or u contains "whereby.com" or u contains "meet.jit.si" then
                        set outLines to outLines & (name of t) & "|||" & u & linefeed
                    end if
                end try
            end repeat
            return outLines
        end tell
        """
        let res = runOsaWithTimeout(script, timeoutMs: 350)
        if !res.isEmpty {
            for line in res.components(separatedBy: .newlines) where !line.isEmpty {
                let parts = line.components(separatedBy: "|||")
                let tabTitle = parts.first ?? ""
                let tabUrl = parts.count > 1 ? parts[1] : ""
                results.append((bundleID: "com.apple.Safari", tabTitle: tabTitle, url: tabUrl))
            }
        }
    }

    return results
}

/// Initializes CoreGraphics/SkyLight WindowServer state on the main thread for standalone CLI
/// runs without showing a Dock icon. Prevents macOS `CGS_REQUIRE_INIT` SIGABRT inside
/// `SCContentFilter(desktopIndependentWindow:)`.
func ensureWindowServerInitialized() {
    _ = CGMainDisplayID()
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
}

@available(macOS 13.0, *)
final class SingleFrameCaptureOutput: NSObject, SCStreamOutput, @unchecked Sendable {
    private let lock = NSLock()
    private var capturedImage: CGImage? = nil
    private let ciContext = CIContext()

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen else { return }
        lock.lock()
        let alreadyHave = capturedImage != nil
        lock.unlock()
        if alreadyHave { return }

        guard let pxBuf = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let w = CVPixelBufferGetWidth(pxBuf)
        let h = CVPixelBufferGetHeight(pxBuf)
        guard w > 16, h > 16 else { return }
        let ciImg = CIImage(cvPixelBuffer: pxBuf)
        guard let cgImg = ciContext.createCGImage(ciImg, from: CGRect(x: 0, y: 0, width: w, height: h)) else {
            return
        }
        lock.lock()
        if capturedImage == nil {
            capturedImage = cgImg
        }
        lock.unlock()
    }

    func image() -> CGImage? {
        lock.lock()
        defer { lock.unlock() }
        return capturedImage
    }
}

@available(macOS 13.0, *)
func captureSingleFrameViaSCStream(
    filter: SCContentFilter,
    width: Int,
    height: Int,
    sourceRect: CGRect? = nil
) async -> CGImage? {
    let cfg = SCStreamConfiguration()
    cfg.width = max(2, width)
    cfg.height = max(2, height)
    cfg.scalesToFit = true
    cfg.showsCursor = false
    cfg.capturesAudio = false
    cfg.pixelFormat = kCVPixelFormatType_32BGRA
    cfg.minimumFrameInterval = CMTime(value: 1, timescale: 15)
    cfg.queueDepth = 3
    if let rect = sourceRect, !rect.isNull, rect.width >= 32, rect.height >= 32 {
        cfg.sourceRect = rect
    }

    let output = SingleFrameCaptureOutput()
    let stream = SCStream(filter: filter, configuration: cfg, delegate: nil)
    do {
        try stream.addStreamOutput(
            output,
            type: .screen,
            sampleHandlerQueue: DispatchQueue(label: "ai.backtext.sck.oneshot")
        )
        try await stream.startCapture()
        let deadline = Date().addingTimeInterval(2.5)
        while output.image() == nil && Date() < deadline {
            try? await Task.sleep(nanoseconds: 40_000_000)
        }
        try? await stream.stopCapture()
        return output.image()
    } catch {
        try? await stream.stopCapture()
        return nil
    }
}

func cropDisplayImage(_ fullImg: CGImage, dispFrame: CGRect, targetFrame: CGRect) -> CGImage {
    let inter = targetFrame.intersection(dispFrame)
    guard !inter.isNull, inter.width >= 80.0, inter.height >= 60.0 else {
        return fullImg
    }
    let scaleX = CGFloat(fullImg.width) / max(1.0, dispFrame.width)
    let scaleY = CGFloat(fullImg.height) / max(1.0, dispFrame.height)
    let relX = max(0.0, (inter.origin.x - dispFrame.origin.x) * scaleX)
    let relY = max(0.0, (inter.origin.y - dispFrame.origin.y) * scaleY)
    let cropW = min(CGFloat(fullImg.width) - relX, inter.width * scaleX)
    let cropH = min(CGFloat(fullImg.height) - relY, inter.height * scaleY)
    if cropW >= 80.0 && cropH >= 60.0,
       let cropped = fullImg.cropping(to: CGRect(x: relX, y: relY, width: cropW, height: cropH)) {
        return cropped
    }
    return fullImg
}

@available(macOS 13.0, *)
func captureSCWindowImage(
    targetWin: SCWindow,
    content: SCShareableContent
) async -> (CGImage?, String?) {
    let srcW = max(2.0, Double(targetWin.frame.width))
    let srcH = max(2.0, Double(targetWin.frame.height))
    let maxW = 2560.0
    let maxH = 1600.0
    let scale = min(2.0, min(maxW / srcW, maxH / srcH))
    let outW = max(2, Int((srcW * scale).rounded()))
    let outH = max(2, Int((srcH * scale).rounded()))
    var tierErrors: [String] = []

    let matchingDisplay = content.displays.first { $0.frame.intersects(targetWin.frame) } ?? content.displays.first
    let windowSourceRect: CGRect? = matchingDisplay.flatMap { disp in
        let inter = targetWin.frame.intersection(disp.frame)
        guard !inter.isNull, inter.width >= 80, inter.height >= 60 else { return nil }
        return CGRect(
            x: inter.origin.x - disp.frame.origin.x,
            y: inter.origin.y - disp.frame.origin.y,
            width: inter.width,
            height: inter.height
        )
    }

    if #available(macOS 14.0, *) {
        // Tier 1: Direct desktop-independent window capture (works even when occluded by backtext!)
        do {
            let filter = SCContentFilter(desktopIndependentWindow: targetWin)
            let cfg = SCStreamConfiguration()
            cfg.width = outW
            cfg.height = outH
            cfg.scalesToFit = true
            cfg.showsCursor = false
            cfg.capturesAudio = false
            cfg.pixelFormat = kCVPixelFormatType_32BGRA
            cfg.captureResolution = .best
            let img = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
            return (img, nil)
        } catch {
            tierErrors.append("tier1: \(error.localizedDescription)")
        }

        // Tier 2: Display-scoped single-window capture (helps with Electron/GPU-composited windows)
        if let disp = matchingDisplay {
            do {
                let filter = SCContentFilter(display: disp, including: [targetWin])
                let cfg = SCStreamConfiguration()
                cfg.width = outW
                cfg.height = outH
                cfg.scalesToFit = true
                cfg.showsCursor = false
                cfg.capturesAudio = false
                cfg.pixelFormat = kCVPixelFormatType_32BGRA
                cfg.captureResolution = .best
                if let rect = windowSourceRect {
                    cfg.sourceRect = rect
                }
                let img = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
                return (img, nil)
            } catch {
                tierErrors.append("tier2: \(error.localizedDescription)")
            }

            // Tier 3: Display capture excluding backtext itself, cropped to the target window frame
            do {
                let excludeApps = content.applications.filter {
                    $0.bundleIdentifier.lowercased().hasPrefix("ai.backtext.")
                        || $0.applicationName.lowercased() == "backtext"
                }
                let filter = SCContentFilter(display: disp, excludingApplications: excludeApps, exceptingWindows: [])
                let dispW = max(2, Int(disp.frame.width))
                let dispH = max(2, Int(disp.frame.height))
                let cfg = SCStreamConfiguration()
                cfg.width = min(dispW * 2, 2560)
                cfg.height = min(dispH * 2, 1600)
                cfg.scalesToFit = true
                cfg.showsCursor = false
                cfg.capturesAudio = false
                cfg.pixelFormat = kCVPixelFormatType_32BGRA
                let fullImg = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
                return (cropDisplayImage(fullImg, dispFrame: disp.frame, targetFrame: targetWin.frame), nil)
            } catch {
                tierErrors.append("tier3: \(error.localizedDescription)")
            }
        }
    }

    // Tier 4: One-shot SCStream video frame capture (works on macOS 13+ & when SCScreenshotManager fails)
    if let disp = matchingDisplay {
        let winFilter = SCContentFilter(display: disp, including: [targetWin])
        if let img = await captureSingleFrameViaSCStream(
            filter: winFilter,
            width: outW,
            height: outH,
            sourceRect: windowSourceRect
        ) {
            return (img, nil)
        }
        let excludeApps = content.applications.filter {
            $0.bundleIdentifier.lowercased().hasPrefix("ai.backtext.")
                || $0.applicationName.lowercased() == "backtext"
        }
        let dispFilter = SCContentFilter(display: disp, excludingApplications: excludeApps, exceptingWindows: [])
        let dispW = max(2, min(Int(disp.frame.width) * 2, 2560))
        let dispH = max(2, min(Int(disp.frame.height) * 2, 1600))
        if let fullImg = await captureSingleFrameViaSCStream(filter: dispFilter, width: dispW, height: dispH) {
            return (cropDisplayImage(fullImg, dispFrame: disp.frame, targetFrame: targetWin.frame), nil)
        }
        tierErrors.append("tier4: SCStream produced no frame")
    } else {
        tierErrors.append("no matching SCDisplay")
    }

    return (nil, tierErrors.joined(separator: "; "))
}

@available(macOS 13.0, *)
func captureFrontmostSCImage() async -> ((CGImage, String, String)?, String?) {
    do {
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        guard let frontApp = NSWorkspace.shared.frontmostApplication else {
            return (nil, "no frontmost application")
        }
        let frontPID = frontApp.processIdentifier
        let candidates = content.windows.filter {
            $0.owningApplication?.processID == frontPID
                && $0.windowLayer == 0
                && $0.frame.width > 160
                && $0.frame.height > 120
        }
        guard let targetWin = candidates.max(by: {
            ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height)
        }) else {
            return (nil, "no eligible frontmost window for \(frontApp.localizedName ?? "unknown")")
        }
        let (maybeImg, err) = await captureSCWindowImage(targetWin: targetWin, content: content)
        guard let img = maybeImg else {
            return (nil, err ?? "window capture returned nil")
        }
        let appName = targetWin.owningApplication?.applicationName ?? (frontApp.localizedName ?? "")
        let winTitle = (targetWin.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return ((img, appName, winTitle), nil)
    } catch {
        return (nil, "SCShareableContent failed: \(error.localizedDescription)")
    }
}

func isBrowserBundleID(_ bundleIDLower: String) -> Bool {
    return bundleIDLower.contains("com.google.chrome")
        || bundleIDLower.contains("org.chromium.chromium")
        || bundleIDLower.contains("com.microsoft.edgemac")
        || bundleIDLower.contains("company.thebrowser.")
        || bundleIDLower.contains("com.brave.browser")
        || bundleIDLower.contains("com.vivaldi.vivaldi")
        || bundleIDLower.contains("com.apple.safari")
        || bundleIDLower.contains("org.mozilla.firefox")
        || bundleIDLower.contains("org.mozilla.librewolf")
        || bundleIDLower.contains("app.zen-browser")
        || bundleIDLower.contains("com.kagi.kagimacos")
        || bundleIDLower.contains("com.operasoftware.opera")
}

func isPrivateOrPasswordWindow(bundleIDLower: String, appNameLower: String, titleLower: String) -> Bool {
    if titleLower.contains("incognito")
        || titleLower.contains("inkognito")
        || titleLower.contains("private browsing")
        || titleLower.contains("privates surfen")
        || titleLower.contains("inprivate")
    {
        return true
    }
    let blocked = ["1password", "bitwarden", "keepass", "keychain", "schlüsselbund", "passwords", "passwörter"]
    return blocked.contains { bundleIDLower.contains($0) || appNameLower.contains($0) }
}

struct OnScreenCGWindowInfo {
    let windowID: CGWindowID
    let ownerPID: pid_t
    let ownerName: String
    let title: String
    let layer: Int
    let frame: CGRect
}

func onScreenCGWindows() -> [OnScreenCGWindowInfo] {
    guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
        return []
    }
    var out: [OnScreenCGWindowInfo] = []
    out.reserveCapacity(list.count)
    for win in list {
        guard let num = win[kCGWindowNumber as String] as? NSNumber,
              let pidNum = win[kCGWindowOwnerPID as String] as? NSNumber,
              let bounds = win[kCGWindowBounds as String] as? [String: Any],
              let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary)
        else {
            continue
        }
        let layer = (win[kCGWindowLayer as String] as? Int) ?? 0
        let owner = ((win[kCGWindowOwnerName as String] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let title = ((win[kCGWindowName as String] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        out.append(OnScreenCGWindowInfo(
            windowID: num.uint32Value,
            ownerPID: pidNum.int32Value,
            ownerName: owner,
            title: title,
            layer: layer,
            frame: rect
        ))
    }
    return out
}

func axFrame(_ el: AXUIElement) -> CGRect? {
    var posVal: AnyObject?
    var sizeVal: AnyObject?
    guard AXUIElementCopyAttributeValue(el, kAXPositionAttribute as CFString, &posVal) == .success,
          AXUIElementCopyAttributeValue(el, kAXSizeAttribute as CFString, &sizeVal) == .success,
          let posRef = posVal,
          let sizeRef = sizeVal,
          CFGetTypeID(posRef) == AXValueGetTypeID(),
          CFGetTypeID(sizeRef) == AXValueGetTypeID()
    else {
        return nil
    }
    var pt = CGPoint.zero
    var sz = CGSize.zero
    guard AXValueGetValue(posRef as! AXValue, .cgPoint, &pt),
          AXValueGetValue(sizeRef as! AXValue, .cgSize, &sz),
          sz.width > 1.0,
          sz.height > 1.0
    else {
        return nil
    }
    return CGRect(origin: pt, size: sz)
}

func matchesMeetingAppToken(bundleIDLower: String, appNameLower: String) -> Bool {
    return bundleIDLower.contains("com.microsoft.teams")
        || appNameLower.contains("microsoft teams")
        || appNameLower == "msteams"
        || appNameLower == "teams"
        || bundleIDLower == "us.zoom.xos"
        || appNameLower.contains("zoom")
        || bundleIDLower.contains("webex")
        || appNameLower.contains("webex")
        || bundleIDLower.contains("com.apple.facetime")
        || appNameLower == "facetime"
        || appNameLower.contains("google meet")
        || bundleIDLower.contains("slack")
}

func isLocalShareControlPhrase(_ raw: String) -> Bool {
    let low = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !low.isEmpty, low.count <= 140 else { return false }
    // Ignore idle start buttons that only invite the user to start sharing
    let startButtons = [
        "share screen", "bildschirm teilen", "present now", "präsentation starten",
        "start sharing", "freigabe starten", "bildschirm freigeben",
    ]
    if startButtons.contains(where: { low == $0 }) {
        return false
    }
    let activePhrases = [
        "stop sharing", "freigabe beenden", "freigabe stoppen", "beenden der freigabe",
        "you are sharing", "you're sharing", "sharing your screen", "is sharing your screen",
        "sie teilen ihren bildschirm", "sie geben ihren bildschirm frei", "du teilst deinen bildschirm",
        "teilt ihren bildschirm", "teilt deinen bildschirm", "stop presenting", "präsentation beenden",
        "sie präsentieren", "pause share", "freigabe anhalten", "new share", "neue freigabe",
    ]
    return activePhrases.contains { low.contains($0) }
}

func stripUnreadBadgePrefix(_ raw: String) -> String {
    var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    while s.hasPrefix("(") {
        guard let closeIdx = s.firstIndex(of: ")") else { break }
        let inner = s[s.index(after: s.startIndex)..<closeIdx]
        let isBadge = !inner.isEmpty && inner.allSatisfy { ch in
            ch.isASCII && (ch.isNumber || ch == "+")
        }
        guard isBadge else { break }
        let after = s.index(after: closeIdx)
        s = String(s[after...]).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    return s
}

func isExplicitTeamsIdleTabTitle(_ titleLowerNoBadge: String) -> Bool {
    let t = titleLowerNoBadge.trimmingCharacters(in: .whitespacesAndNewlines)
    let idlePrefixes = [
        "chat |", "chat -", "chat –",
        "kalender |", "calendar |", "kalender -", "calendar -",
        "aktivität |", "activity |", "aktivität -", "activity -",
        "teams |", "teams -",
        "anrufe |", "calls |", "anrufe -", "calls -",
        "onedrive |", "dateien |", "files |",
        "planner |", "aufgaben |", "tasks |",
        "copilot |", "apps |",
    ]
    return idlePrefixes.contains { t.hasPrefix($0) }
}

func isTeamsIdleNavTitle(_ titleLowerNoBadge: String) -> Bool {
    let t = titleLowerNoBadge.trimmingCharacters(in: .whitespacesAndNewlines)
    if t.isEmpty || t == "microsoft teams" || t == "teams" {
        return true
    }
    return isExplicitTeamsIdleTabTitle(t)
}

func hasCallTimerToken(in text: String) -> Bool {
    let chars = Array(text)
    let n = chars.count
    var i = 0
    while i < n {
        if chars[i] == ":" {
            var leftCount = 0
            var l = i - 1
            while l >= 0 && chars[l].isASCII && chars[l].isNumber && leftCount < 3 {
                leftCount += 1
                l -= 1
            }
            let leftBoundaryOk = l < 0 || !(chars[l].isASCII && chars[l].isNumber)
            var rightCount = 0
            var r = i + 1
            while r < n && chars[r].isASCII && chars[r].isNumber && rightCount < 3 {
                rightCount += 1
                r += 1
            }
            let rightBoundaryOk = r >= n || !(chars[r].isASCII && chars[r].isNumber)
            if (leftCount == 1 || leftCount == 2) && rightCount == 2 && leftBoundaryOk && rightBoundaryOk {
                return true
            }
        }
        i += 1
    }
    return false
}

func isRemoteSharePhrase(_ raw: String, strictOnly: Bool = false) -> Bool {
    let low = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !low.isEmpty, low.count <= 180 else { return false }
    if isLocalShareControlPhrase(low) {
        return false
    }
    let strictRemotePhrases = [
        "is sharing", "is presenting", "teilt den bildschirm", "gibt den bildschirm frei",
        "teilt gerade", "präsentiert gerade", "you are viewing", "you're viewing",
        "sie sehen den bildschirm", "sie betrachten", "view options", "ansichtsoptionen",
        "request control", "steuerung anfordern", "take control", "steuerung übernehmen",
        "stop viewing", "präsentation verlassen", "fit to frame", "inhalt an fenster anpassen",
        "an fenster anpassen", "actual size", "tatsächliche größe", "presented by ",
        "präsentiert von ", "shared content", "geteilter inhalt", "freigegebener inhalt",
        "bildschirm wird geteilt", "inhalt wird geteilt", "follow presenter",
        "folgen sie der präsentation", "stop following", "folgen beenden",
    ]
    if strictRemotePhrases.contains(where: { low.contains($0) }) {
        return true
    }
    if strictOnly {
        return false
    }
    let contextRemotePhrases = [
        "shared screen", "geteilter bildschirm", "screen share", "bildschirmfreigabe",
    ]
    return contextRemotePhrases.contains { low.contains($0) }
}

func extractPresenterHint(from raw: String) -> String? {
    for line in raw.components(separatedBy: .newlines) {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 6 && trimmed.count <= 110 else { continue }
        let low = trimmed.lowercased()
        if low.contains("teilt den bildschirm")
            || low.contains("gibt den bildschirm frei")
            || low.contains("präsentiert gerade")
            || low.contains("präsentiert von ")
            || low.contains("presented by ")
            || low.contains("is sharing")
            || low.contains("is presenting")
            || low.contains("you are viewing")
            || low.contains("you're viewing")
            || low.contains("sie sehen den bildschirm")
        {
            return trimmed
        }
    }
    return nil
}

func detectRemoteShareBanner(in ocrText: String) -> String? {
    for line in ocrText.components(separatedBy: .newlines) {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 6 && trimmed.count <= 140 else { continue }
        let low = trimmed.lowercased()
        let strictBanners = [
            "teilt den bildschirm", "gibt den bildschirm frei", "präsentiert gerade",
            "präsentiert von ", "presented by ",
            "is sharing the screen", "is sharing their screen", "is sharing a window",
            "is sharing", "is presenting", "you are viewing", "you're viewing",
            "sie sehen den bildschirm", "ansichtsoptionen", "view options",
            "request control", "steuerung anfordern", "take control", "steuerung übernehmen",
            "fit to frame", "inhalt an fenster anpassen", "an fenster anpassen",
            "präsentation verlassen", "stop viewing", "geteilter inhalt", "shared content",
        ]
        if strictBanners.contains(where: { low.contains($0) }) && !isLocalShareControlPhrase(low) {
            return trimmed
        }
    }
    return nil
}

func hasActiveCallControls(in ocrText: String) -> Bool {
    let low = ocrText.lowercased()
    let hasLeave = low.contains("verlassen")
        || low.contains("auflegen")
        || low.contains("leave")
        || low.contains("hang up")
        || low.contains("end call")
    let controlTokens = [
        "teilen", "share", "kamera", "camera", "mikro", "mic", "stumm", "mute",
        "reagieren", "react", "personen", "people", "teilnehmer", "participants",
        "ansicht", "view", "hand heben", "raise", "bildschirm",
    ]
    var hits = 0
    for tok in controlTokens {
        if low.contains(tok) {
            hits += 1
        }
    }
    if hasLeave && hits >= 2 {
        return true
    }
    if hasCallTimerToken(in: ocrText) && (hasLeave || hits >= 2) {
        return true
    }
    return false
}

func hasMeetingOriginText(in ocrText: String) -> Bool {
    let low = ocrText.lowercased()
    return low.contains("teams.cloud.microsoft")
        || low.contains("teams.microsoft.com")
        || low.contains("teams.live.com")
        || low.contains("meet.google.com")
        || low.contains("zoom.us")
        || low.contains("webex.com")
}

func inspectBannerAndCallChromeFast(in cgImage: CGImage) -> (banner: String?, hasActiveCallChrome: Bool, hasMeetingOrigin: Bool) {
    let w = cgImage.width
    let h = cgImage.height
    guard w >= 120, h >= 120 else { return (nil, false, false) }
    var activeCall = false
    var meetingOrigin = false
    let topH = max(48, min(h, Int((Double(h) * 0.22).rounded())))
    if let topStrip = cgImage.cropping(to: CGRect(x: 0, y: 0, width: w, height: topH)) {
        let topText = runVisionOCR(on: topStrip, fast: true)
        if let banner = detectRemoteShareBanner(in: topText) {
            return (banner, true, true)
        }
        if hasActiveCallControls(in: topText) {
            activeCall = true
        }
        if hasMeetingOriginText(in: topText) {
            meetingOrigin = true
        }
    }
    let botH = max(48, min(h, Int((Double(h) * 0.14).rounded())))
    if h > topH + 20,
       let botStrip = cgImage.cropping(to: CGRect(x: 0, y: max(0, h - botH), width: w, height: botH)) {
        let botText = runVisionOCR(on: botStrip, fast: true)
        if let banner = detectRemoteShareBanner(in: botText) {
            return (banner, true, meetingOrigin)
        }
        if hasActiveCallControls(in: botText) {
            activeCall = true
        }
    }
    return (nil, activeCall, meetingOrigin)
}

func isMeetingStageChromeOrNameLine(_ raw: String) -> Bool {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.count < 3 {
        return true
    }
    let low = trimmed.lowercased()
    let chromeSubstrings = [
        "suchen oder copilot", "search or ask copilot", "https://teams.",
        "teams.cloud.microsoft", "teams.microsoft.com", "teams.live.com",
        "meet.google.com", "warten auf andere", "waiting for others",
        "besprechung läuft", "call in progress", "jetzt besprechen",
        "nachricht eingeben", "type a message", "ungelesen", "kanäle",
    ]
    if chromeSubstrings.contains(where: { low.contains($0) }) {
        return true
    }
    let exactToolbarWords: Set<String> = [
        "chat", "personen", "people", "reagieren", "react", "ansicht", "view",
        "mehr", "more", "kamera", "camera", "mikro", "mic", "stumm", "mute",
        "teilen", "share", "verlassen", "leave", "auflegen", "freigegeben",
        "notizen", "zusammenfassung", "copilot", "aktivität", "activity",
        "kalender", "calendar", "teams", "anrufe", "calls", "onedrive", "apps",
        "besprechung", "meeting", "hand", "raise", "notes", "recap", "shared",
    ]
    if exactToolbarWords.contains(low) {
        return true
    }
    // Pure call timer line like "52:43" or "01:02:15"
    let timerOnly = trimmed.allSatisfy { ($0.isASCII && $0.isNumber) || $0 == ":" || $0 == " " }
    if timerOnly && trimmed.contains(":") {
        return true
    }
    // Likely participant name badge ("Zander, Florian", "Max Mustermann", "MS")
    let hasDigit = trimmed.contains { $0.isASCII && $0.isNumber }
    let uiSymbols = CharacterSet(charactersIn: "/:=()[]{}%@#$€£+*<>|!?;_\\")
    let hasUiSymbol = trimmed.unicodeScalars.contains { uiSymbols.contains($0) }
    if !hasDigit && !hasUiSymbol && trimmed.count <= 28 {
        let words = trimmed.split(whereSeparator: { $0.isWhitespace })
        if words.count == 1 && trimmed.count <= 4 {
            return true
        }
        if words.count == 2 && (trimmed.contains(",") || trimmed.count <= 22) {
            return true
        }
    }
    return false
}

func hasSubstantialScreenShareText(_ ocrText: String, isDocPiP: Bool) -> Bool {
    var substantiveLines = 0
    var substantiveChars = 0
    for line in ocrText.components(separatedBy: .newlines) {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        if isMeetingStageChromeOrNameLine(trimmed) {
            continue
        }
        substantiveLines += 1
        substantiveChars += trimmed.count
    }
    if isDocPiP {
        return (substantiveLines >= 2 && substantiveChars >= 24) || substantiveChars >= 40
    }
    return substantiveLines >= 3 && substantiveChars >= 50
}

struct MeetingShareAXInfo {
    var localShareActive: Bool = false
    var remoteShareActive: Bool = false
    var hasActiveCallControls: Bool = false
    var presenterHint: String? = nil
    var stageRect: CGRect? = nil
}

func inspectMeetingWindowShareAX(
    pid: pid_t,
    bundleID: String,
    appName: String,
    windowTitle: String,
    windowFrame: CGRect,
    isIdleNavTab: Bool
) -> MeetingShareAXInfo {
    var info = MeetingShareAXInfo()
    let winTitleLow = windowTitle.lowercased()
    if !winTitleLow.isEmpty && (winTitleLow.contains("viewing ") || winTitleLow.contains("is sharing") || winTitleLow.contains("teilt den bildschirm")) {
        info.remoteShareActive = true
        info.presenterHint = windowTitle
    }

    let appEl = AXUIElementCreateApplication(pid)
    if isChromiumOrElectronApp(bundleID: bundleID, appName: appName) {
        _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    }
    let windows = axElementArray(appEl, kAXWindowsAttribute)
    guard !windows.isEmpty else { return info }

    let targetAXWin = windows.first { el in
        if let f = axFrame(el) {
            return abs(f.minX - windowFrame.minX) <= 30
                && abs(f.minY - windowFrame.minY) <= 30
                && abs(f.width - windowFrame.width) <= 60
                && abs(f.height - windowFrame.height) <= 60
        }
        if !windowTitle.isEmpty, let t = axStringAttr(el, kAXTitleAttribute) {
            return t == windowTitle
        }
        return false
    } ?? windows.first

    guard let root = targetAXWin else { return info }
    let winArea = max(1.0, Double(windowFrame.width * windowFrame.height))
    var bestStageScore = 0.0
    var visited = 0
    let maxNodes = 420
    var callControlHits = 0
    var hasLeaveButton = false

    var stack: [(AXUIElement, Int)] = [(root, 0)]
    while let (el, depth) = stack.popLast(), visited < maxNodes {
        visited += 1
        let role = axStringAttr(el, kAXRoleAttribute) ?? ""
        var combinedLabelLow = ""
        for attr in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, "AXHelp"] {
            if let raw = axStringAttr(el, attr)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !raw.isEmpty, raw.count <= 220 {
                let low = raw.lowercased()
                if combinedLabelLow.isEmpty {
                    combinedLabelLow = low
                } else {
                    combinedLabelLow.append(" ")
                    combinedLabelLow.append(low)
                }
                if isLocalShareControlPhrase(raw) {
                    info.localShareActive = true
                } else if isRemoteSharePhrase(raw, strictOnly: isIdleNavTab) {
                    info.remoteShareActive = true
                    if info.presenterHint == nil {
                        info.presenterHint = extractPresenterHint(from: raw)
                    }
                }
                if low == "verlassen" || low == "leave" || low.contains("besprechung verlassen") || low.contains("leave call") || low.contains("auflegen") || low.contains("hang up") {
                    hasLeaveButton = true
                } else if low.contains("stumm") || low.contains("mute") || low.contains("kamera") || low.contains("camera") || low.contains("hand heben") || low.contains("raise hand") || low.contains("bildschirm teilen") || low.contains("share screen") {
                    callControlHits += 1
                }
            }
        }

        // Never pick AXWebArea (the full browser viewport including Teams search bar & app rail) as stageRect.
        if depth >= 1 && (role == "AXImage" || role == "AXCanvas" || role == "AXVideo" || role == "AXGroup" || role == "AXScrollArea") {
            if let f = axFrame(el) {
                let area = Double(f.width * f.height)
                let ratio = area / winArea
                let minW: CGFloat = windowFrame.width < 520.0 ? 220.0 : 340.0
                let minH: CGFloat = windowFrame.height < 400.0 ? 140.0 : 220.0
                let meaningfullySmaller = f.width <= windowFrame.width - 36.0 || f.height <= windowFrame.height - 48.0
                let belowTopChrome = windowFrame.height < 480.0 || f.minY >= windowFrame.minY + 42.0
                let isStageHint = role == "AXCanvas"
                    || role == "AXVideo"
                    || combinedLabelLow.contains("stage")
                    || combinedLabelLow.contains("bühne")
                    || combinedLabelLow.contains("screen")
                    || combinedLabelLow.contains("bildschirm")
                    || combinedLabelLow.contains("present")
                    || combinedLabelLow.contains("präsent")
                    || combinedLabelLow.contains("shared")
                    || combinedLabelLow.contains("freigegeb")
                    || combinedLabelLow.contains("content")
                    || combinedLabelLow.contains("inhalt")
                if f.width >= minW && f.height >= minH && ratio >= 0.24 && ratio <= 0.90 && meaningfullySmaller && (belowTopChrome || isStageHint) {
                    let candidateScore = area * (isStageHint ? 2.5 : 1.0)
                    if candidateScore > bestStageScore {
                        bestStageScore = candidateScore
                        info.stageRect = f
                    }
                }
            }
        }

        if depth < 12 {
            let children = axElementArray(el, kAXChildrenAttribute)
            if !children.isEmpty {
                for ch in children.prefix(40).reversed() {
                    stack.append((ch, depth + 1))
                }
            }
        }
    }

    if hasLeaveButton && callControlHits >= 1 {
        info.hasActiveCallControls = true
    }
    return info
}

func detectActiveLocalShare(cgWins: [OnScreenCGWindowInfo], meetingPIDs: Set<pid_t>) -> (active: Bool, borderFrames: [CGRect], label: String?) {
    var active = false
    var borders: [CGRect] = []
    var unnamedMeetingOverlays: [CGRect] = []
    var label: String? = nil

    for w in cgWins {
        let ownerLow = w.ownerName.lowercased()
        let titleLow = w.title.lowercased()
        if ownerLow == "backtext" || ownerLow.hasPrefix("ai.backtext.") {
            continue
        }
        let isLikelyMeetingOrBrowser = meetingPIDs.contains(w.ownerPID)
            || ownerLow.contains("teams")
            || ownerLow.contains("zoom")
            || ownerLow.contains("webex")
            || ownerLow.contains("chrome")
            || ownerLow.contains("edge")
            || ownerLow.contains("safari")
            || ownerLow.contains("firefox")
            || ownerLow.contains("brave")
            || ownerLow.contains("arc")
            || ownerLow.contains("slack")

        if isLocalShareControlPhrase(w.title) {
            active = true
            if label == nil {
                label = w.title
            }
        }

        if isLikelyMeetingOrBrowser && w.layer > 0 {
            if w.frame.width >= 300.0 && w.frame.height >= 200.0 {
                let explicitBorderHint = titleLow.contains("sharing")
                    || titleLow.contains("freigabe")
                    || titleLow.contains("border")
                    || titleLow.contains("frame")
                    || titleLow.contains("outline")
                if explicitBorderHint {
                    borders.append(w.frame)
                } else if titleLow.isEmpty && (ownerLow.contains("zoom") || ownerLow.contains("teams")) {
                    // Only treat unnamed floating Zoom/Teams frames as share borders if an explicit
                    // local-share bar is also active — otherwise a floating Teams Document PiP window
                    // would be misclassified as a local screen-share border!
                    unnamedMeetingOverlays.append(w.frame)
                }
            } else if w.frame.width >= 120.0 && w.frame.height >= 24.0 && w.frame.height <= 120.0 {
                // Floating compact share bar — inspect its owner window title/AX safely
                let barHint = titleLow.contains("sharing")
                    || titleLow.contains("freigabe")
                    || titleLow.contains("präsent")
                    || titleLow.contains("present")
                if barHint {
                    active = true
                    if label == nil && !w.title.isEmpty {
                        label = w.title
                    }
                }
            }
        }
    }

    if active && !unnamedMeetingOverlays.isEmpty {
        borders.append(contentsOf: unnamedMeetingOverlays)
    }

    return (active, borders, label)
}

/// Tells whether the user shares their own screen. `sharing` is null when a permission is missing,
/// because window titles and meeting controls cannot be read then.
func handleShareState() {
    guard CGPreflightScreenCaptureAccess(), AXIsProcessTrusted() else {
        JSONOut.emit(["sharing": NSNull()])
        return
    }
    let cgWins = onScreenCGWindows()
    let meetingApps = ["teams", "zoom", "webex", "slack"]
    let browsers = ["chrome", "edge", "safari", "firefox", "brave", "arc", "opera", "vivaldi"]
    let meetingTitles = ["teams", "meet", "zoom", "webex", "whereby", "jitsi"]
    var pids = Set<pid_t>()
    var candidates: [OnScreenCGWindowInfo] = []
    for w in cgWins {
        let owner = w.ownerName.lowercased()
        let title = w.title.lowercased()
        let isMeetingApp = meetingApps.contains { owner.contains($0) }
        let isMeetingTab = browsers.contains { owner.contains($0) } && meetingTitles.contains { title.contains($0) }
        if isMeetingApp || isMeetingTab {
            pids.insert(w.ownerPID)
            if w.frame.width >= 120.0 && w.frame.height >= 24.0 {
                candidates.append(w)
            }
        }
    }
    var sharing = detectActiveLocalShare(cgWins: cgWins, meetingPIDs: pids).active
    for w in candidates.prefix(5) where !sharing {
        let app = NSRunningApplication(processIdentifier: w.ownerPID)
        sharing = inspectMeetingWindowShareAX(
            pid: w.ownerPID,
            bundleID: app?.bundleIdentifier ?? "",
            appName: w.ownerName,
            windowTitle: w.title,
            windowFrame: w.frame,
            isIdleNavTab: false
        ).localShareActive
    }
    JSONOut.emit(["sharing": sharing])
}

func framesClose(_ a: CGRect, _ b: CGRect, tol: CGFloat = 22.0) -> Bool {
    return abs(a.minX - b.minX) <= tol
        && abs(a.minY - b.minY) <= tol
        && abs(a.width - b.width) <= tol
        && abs(a.height - b.height) <= tol
}

func cropWindowImage(_ img: CGImage, winFrame: CGRect, stageFrame: CGRect) -> CGImage {
    let inter = stageFrame.intersection(winFrame)
    let minW: CGFloat = winFrame.width < 520.0 ? 220.0 : 320.0
    let minH: CGFloat = winFrame.height < 400.0 ? 140.0 : 200.0
    guard !inter.isNull, inter.width >= minW, inter.height >= minH else {
        return img
    }
    let scaleX = CGFloat(img.width) / max(1.0, winFrame.width)
    let scaleY = CGFloat(img.height) / max(1.0, winFrame.height)
    let relX = max(0.0, (inter.origin.x - winFrame.origin.x) * scaleX)
    let relY = max(0.0, (inter.origin.y - winFrame.origin.y) * scaleY)
    let cropW = min(CGFloat(img.width) - relX, inter.width * scaleX)
    let cropH = min(CGFloat(img.height) - relY, inter.height * scaleY)
    guard cropW >= minW && cropH >= minH,
          let cropped = img.cropping(to: CGRect(x: relX, y: relY, width: cropW, height: cropH))
    else {
        return img
    }
    return cropped
}

/// Removes the browser Document PiP URL bar and Teams compact call control strip (~72pt top chrome).
func cropDocumentPiPChrome(_ img: CGImage, winFrame: CGRect) -> CGImage {
    let scaleY = CGFloat(img.height) / max(1.0, winFrame.height)
    let topPx = min(Int((CGFloat(img.height) * 0.26).rounded()), Int((72.0 * scaleY).rounded()))
    guard topPx >= 20, img.height - topPx >= 150,
          let cropped = img.cropping(to: CGRect(x: 0, y: topPx, width: img.width, height: img.height - topPx))
    else {
        return img
    }
    return cropped
}

/// Removes the Teams Web / PWA top title & "Suchen oder Copilot fragen" search bar when AX did not provide a stage rect.
func cropTeamsWebTopChrome(_ img: CGImage, winFrame: CGRect) -> CGImage {
    guard winFrame.height >= 480.0 else { return img }
    let scaleY = CGFloat(img.height) / max(1.0, winFrame.height)
    let topPx = min(Int((CGFloat(img.height) * 0.11).rounded()), Int((68.0 * scaleY).rounded()))
    guard topPx >= 24, img.height - topPx >= 260,
          let cropped = img.cropping(to: CGRect(x: 0, y: topPx, width: img.width, height: img.height - topPx))
    else {
        return img
    }
    return cropped
}

func isDocumentPiPMeetingWindow(
    bundleIDLower: String,
    appNameLower: String,
    titleLower: String,
    layer: Int,
    frame: CGRect
) -> Bool {
    guard layer > 0 && layer <= 10 else { return false }
    guard frame.width >= 240.0 && frame.height >= 160.0 else { return false }
    if isLocalShareControlPhrase(titleLower)
        || titleLower.contains("border")
        || titleLower.contains("outline")
    {
        return false
    }
    if matchesMeetingAppToken(bundleIDLower: bundleIDLower, appNameLower: appNameLower) {
        return true
    }
    if isBrowserBundleID(bundleIDLower) {
        return titleLower.contains("teams.cloud.microsoft")
            || titleLower.contains("teams.microsoft")
            || titleLower.contains("teams.live")
            || titleLower.contains("microsoft teams")
            || titleLower.contains("meet.google")
            || titleLower.contains("google meet")
            || titleLower.contains("zoom.us")
            || titleLower.contains("zoom meeting")
            || titleLower.contains("picture in picture")
            || titleLower.contains("picture-in-picture")
            || titleLower.contains("bild-im-bild")
    }
    return false
}

@available(macOS 13.0, *)
func captureSharedDisplaySCImage(display: SCDisplay, content: SCShareableContent) async -> (CGImage?, String?) {
    let excludeApps = content.applications.filter {
        $0.bundleIdentifier.lowercased().hasPrefix("ai.backtext.")
            || $0.applicationName.lowercased() == "backtext"
    }
    let filter = SCContentFilter(display: display, excludingApplications: excludeApps, exceptingWindows: [])
    let dispW = max(2.0, Double(display.frame.width))
    let dispH = max(2.0, Double(display.frame.height))
    let scale = min(2.0, min(2560.0 / dispW, 1600.0 / dispH))
    let outW = max(2, Int((dispW * scale).rounded()))
    let outH = max(2, Int((dispH * scale).rounded()))

    if #available(macOS 14.0, *) {
        do {
            let cfg = SCStreamConfiguration()
            cfg.width = outW
            cfg.height = outH
            cfg.scalesToFit = true
            cfg.showsCursor = false
            cfg.capturesAudio = false
            cfg.pixelFormat = kCVPixelFormatType_32BGRA
            cfg.captureResolution = .best
            let img = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
            return (img, nil)
        } catch {
            // Fall through to one-shot SCStream
        }
    }
    if let img = await captureSingleFrameViaSCStream(filter: filter, width: outW, height: outH) {
        return (img, nil)
    }
    return (nil, "shared display capture failed")
}

struct CaptureOutcome {
    let image: CGImage
    let appName: String
    let windowTitle: String
    let shareMode: String?
    let presenterHint: String?
    let precomputedOcr: String?
}

@available(macOS 13.0, *)
struct RankedMeetingWindow {
    let win: SCWindow
    let score: Int
    let area: Double
    let isDocPiP: Bool
    let isExplicitIdleNav: Bool
    let isTeamsWebOrPWA: Bool
    let requiresOriginConfirm: Bool
}

/// Captures only genuinely shared screen content during a meeting:
/// 1) Local share active -> shared window matched by Zoom/Teams border overlay, shared display,
///    or frontmost non-meeting/non-private window being presented.
/// 2) Remote share active -> ranked meeting windows (preferring active call / Document PiP windows
///    over idle Teams Chat/Calendar tabs), cropped to the inner stage when AX exposes it or via
///    Teams Web / PiP chrome trimming, confirmed via AX, fast banner OCR, or WebRTC stage content.
/// 3) No active share -> returns `no_active_screenshare` unless `allowFallback` is true (manual click).
@available(macOS 13.0, *)
func captureMeetingWindowSCImage(
    preferredApp: String?,
    allowFallback: Bool = false,
    customWords: [String] = [],
    lastDhash: UInt64? = nil
) async -> (CaptureOutcome?, String?) {
    do {
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        let cgWins = onScreenCGWindows()
        let prefLow = (preferredApp ?? "").lowercased()
        let frontPID = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0

        let eligible = content.windows.filter { win in
            let bid = (win.owningApplication?.bundleIdentifier ?? "").lowercased()
            let appLow = (win.owningApplication?.applicationName ?? "").lowercased()
            let tLow = (win.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if bid.hasPrefix("ai.backtext.") || appLow == "backtext" {
                return false
            }
            if win.windowLayer == 0 {
                return win.frame.width >= 320.0 && win.frame.height >= 220.0
            }
            if isDocumentPiPMeetingWindow(
                bundleIDLower: bid,
                appNameLower: appLow,
                titleLower: tLow,
                layer: win.windowLayer,
                frame: win.frame
            ) {
                return true
            }
            // Chromium/Edge Document PiP sometimes leaves SCWindow.title empty or "Untitled".
            return isBrowserBundleID(bid)
                && win.windowLayer > 0 && win.windowLayer <= 10
                && win.frame.width >= 260.0 && win.frame.height >= 180.0
                && (tLow.isEmpty || tLow == "untitled")
        }

        var browserWinCounts: [String: Int] = [:]
        var visibleBrowserBundles: Set<String> = []
        for w in eligible where w.windowLayer == 0 {
            let bid = w.owningApplication?.bundleIdentifier ?? ""
            if !bid.isEmpty {
                browserWinCounts[bid, default: 0] += 1
                if isBrowserBundleID(bid.lowercased()) {
                    visibleBrowserBundles.insert(bid.lowercased())
                }
            }
        }

        func rankWindows(activeBrowserTabs: [(bundleID: String, tabTitle: String, url: String)]) -> ([RankedMeetingWindow], Set<pid_t>) {
            var ranked: [RankedMeetingWindow] = []
            var meetingPIDs: Set<pid_t> = []
            // Visit layer-0 windows first so meetingPIDs is populated before checking unnamed browser PiP windows.
            let orderedEligible = eligible.sorted { $0.windowLayer < $1.windowLayer }

            for win in orderedEligible {
                let rawBid = win.owningApplication?.bundleIdentifier ?? ""
                let bid = rawBid.lowercased()
                let rawApp = win.owningApplication?.applicationName ?? ""
                let appLow = rawApp.lowercased()
                let rawTitle = (win.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let cleanedTitle = stripUnreadBadgePrefix(rawTitle)
                let tLow = cleanedTitle.lowercased()
                let area = Double(win.frame.width * win.frame.height)
                let pid = win.owningApplication?.processID ?? 0

                if isPrivateOrPasswordWindow(bundleIDLower: bid, appNameLower: appLow, titleLower: tLow) {
                    continue
                }

                let explicitDocPiP = isDocumentPiPMeetingWindow(
                    bundleIDLower: bid,
                    appNameLower: appLow,
                    titleLower: tLow,
                    layer: win.windowLayer,
                    frame: win.frame
                )
                let unnamedBrowserPiP = !explicitDocPiP
                    && isBrowserBundleID(bid)
                    && win.windowLayer > 0 && win.windowLayer <= 10
                    && (tLow.isEmpty || tLow == "untitled")
                    && meetingPIDs.contains(pid)
                let isDocPiP = explicitDocPiP || unnamedBrowserPiP
                let isTeamsApp = bid.contains("com.microsoft.teams")
                    || appLow.contains("microsoft teams")
                    || appLow == "msteams"
                    || appLow == "teams"
                let isTeamsPWA = isTeamsApp && (bid.contains(".app.") || appLow.contains("(pwa)"))
                let isExplicitIdle = isExplicitTeamsIdleTabTitle(tLow)
                let isIdleNav = isTeamsIdleNavTitle(tLow)
                var isTeamsWebOrPWA = isTeamsPWA
                var score = 0

                if isTeamsApp {
                    meetingPIDs.insert(pid)
                    if isDocPiP {
                        score = 1320
                        isTeamsWebOrPWA = true
                    } else if !isIdleNav {
                        score = 1180
                        if tLow.contains("besprechung")
                            || tLow.contains("meeting")
                            || tLow.contains("anruf")
                            || tLow.contains("call")
                            || tLow.contains("freigabe")
                            || tLow.contains("sharing")
                            || tLow.contains("präsentation")
                            || tLow.contains("presenting")
                            || tLow.contains("viewing")
                        {
                            score += 150
                        }
                    } else if isExplicitIdle {
                        score = 620
                    } else {
                        score = 760
                    }
                    if prefLow.contains("teams") { score += 120 }
                } else if isBrowserBundleID(bid) {
                    let isTeamsBrowserTitle = tLow.contains("microsoft teams")
                        || tLow.contains("teams.microsoft")
                        || tLow.contains("teams.live")
                        || tLow.contains("teams.cloud.microsoft")
                    let tabMatch = activeBrowserTabs.first { tab in
                        if tab.bundleID.lowercased() != bid { return false }
                        let tabLow = stripUnreadBadgePrefix(tab.tabTitle).lowercased()
                        if !tabLow.isEmpty && !tLow.isEmpty && (tLow.contains(tabLow) || tabLow.contains(tLow)) {
                            return true
                        }
                        return win.windowLayer == 0 && (browserWinCounts[rawBid] ?? 0) == 1
                    }
                    if isDocPiP {
                        meetingPIDs.insert(pid)
                        score = unnamedBrowserPiP ? 1260 : 1310
                        if isTeamsBrowserTitle || tLow.contains("teams") {
                            isTeamsWebOrPWA = true
                            if prefLow.contains("teams") { score += 120 }
                        } else if tLow.contains("meet") && prefLow.contains("meet") {
                            score += 120
                        } else if tLow.contains("zoom") && prefLow.contains("zoom") {
                            score += 120
                        }
                    } else if let tm = tabMatch {
                        meetingPIDs.insert(pid)
                        let uLow = tm.url.lowercased()
                        if uLow.contains("teams") {
                            isTeamsWebOrPWA = true
                        }
                        score = isExplicitIdle ? 640 : 1140
                        if uLow.contains("teams") && prefLow.contains("teams") { score += 120 }
                        else if uLow.contains("meet.google") && prefLow.contains("meet") { score += 120 }
                        else if uLow.contains("zoom.us") && prefLow.contains("zoom") { score += 120 }
                    } else if isTeamsBrowserTitle
                        || tLow.contains("google meet")
                        || tLow.hasPrefix("meet - ")
                        || tLow.hasPrefix("meet – ")
                        || tLow.contains("zoom meeting")
                        || tLow.contains("zoom workplace")
                        || tLow.contains("whereby")
                        || tLow.contains("jitsi")
                    {
                        meetingPIDs.insert(pid)
                        if isTeamsBrowserTitle {
                            isTeamsWebOrPWA = true
                        }
                        if isTeamsBrowserTitle && isExplicitIdle {
                            score = 620
                        } else {
                            score = 1080
                            if !isIdleNav { score += 80 }
                        }
                        if tLow.contains("teams") && prefLow.contains("teams") { score += 120 }
                    }
                } else if bid == "us.zoom.xos" || appLow.contains("zoom") {
                    meetingPIDs.insert(pid)
                    if isDocPiP {
                        score = 1160
                    } else if tLow.contains("zoom meeting") || tLow.contains("screen") || tLow.contains("freigabe") || tLow.contains("webinar") || area > 350_000.0 {
                        score = 1120
                    } else {
                        score = 680
                    }
                    if prefLow.contains("zoom") { score += 120 }
                } else if bid.contains("webex") || appLow.contains("webex") {
                    meetingPIDs.insert(pid)
                    score = 1050
                    if prefLow.contains("webex") { score += 120 }
                } else if (bid.contains("slack") || appLow.contains("slack")) && tLow.contains("huddle") {
                    meetingPIDs.insert(pid)
                    score = 1020
                } else if bid == "com.apple.facetime" || appLow == "facetime" {
                    meetingPIDs.insert(pid)
                    score = 980
                }

                if score > 0 {
                    ranked.append(RankedMeetingWindow(
                        win: win,
                        score: score,
                        area: area,
                        isDocPiP: isDocPiP,
                        isExplicitIdleNav: isExplicitIdle && !isDocPiP,
                        isTeamsWebOrPWA: isTeamsWebOrPWA,
                        requiresOriginConfirm: unnamedBrowserPiP
                    ))
                }
            }

            ranked.sort { lhs, rhs in
                if lhs.score != rhs.score { return lhs.score > rhs.score }
                return lhs.area > rhs.area
            }
            return (ranked, meetingPIDs)
        }

        var (rankedCandidates, meetingPIDs) = rankWindows(activeBrowserTabs: [])
        let topScore = rankedCandidates.first?.score ?? 0
        if topScore < 1000 && !visibleBrowserBundles.isEmpty {
            let tabs = findActiveBrowserMeetingTabs(onlyBundles: visibleBrowserBundles)
            if !tabs.isEmpty {
                let (tabRanked, tabPIDs) = rankWindows(activeBrowserTabs: tabs)
                meetingPIDs.formUnion(tabPIDs)
                if (tabRanked.first?.score ?? 0) > topScore {
                    rankedCandidates = tabRanked
                }
            }
        }

        let topCandidates = Array(rankedCandidates.prefix(3))
        let primaryMeetingWin = topCandidates.first?.win

        let localInfo = detectActiveLocalShare(cgWins: cgWins, meetingPIDs: meetingPIDs)
        var candidateAX: [CGWindowID: MeetingShareAXInfo] = [:]
        var anyAXLocalShare = false
        for cand in topCandidates {
            if let mPID = cand.win.owningApplication?.processID {
                let bid = cand.win.owningApplication?.bundleIdentifier ?? ""
                let appName = cand.win.owningApplication?.applicationName ?? ""
                let mTitle = (cand.win.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let axInfo = inspectMeetingWindowShareAX(
                    pid: mPID,
                    bundleID: bid,
                    appName: appName,
                    windowTitle: mTitle,
                    windowFrame: cand.win.frame,
                    isIdleNavTab: cand.isExplicitIdleNav
                )
                candidateAX[cand.win.windowID] = axInfo
                if axInfo.localShareActive {
                    anyAXLocalShare = true
                }
            }
        }

        let localShareDetected = localInfo.active || anyAXLocalShare

        // 1. Local Screen Share: prefer the exact bordered SCWindow or SCDisplay, else active non-meeting window
        if localShareDetected || !localInfo.borderFrames.isEmpty {
            for bf in localInfo.borderFrames {
                if let matchedWin = eligible.first(where: { win in
                    if win.windowLayer != 0 { return false }
                    let bid = (win.owningApplication?.bundleIdentifier ?? "").lowercased()
                    let appLow = (win.owningApplication?.applicationName ?? "").lowercased()
                    let tLow = (win.title ?? "").lowercased()
                    if win.windowID == primaryMeetingWin?.windowID { return false }
                    if isPrivateOrPasswordWindow(bundleIDLower: bid, appNameLower: appLow, titleLower: tLow) {
                        return false
                    }
                    return framesClose(bf, win.frame)
                }) {
                    let (maybeImg, err) = await captureSCWindowImage(targetWin: matchedWin, content: content)
                    if let img = maybeImg {
                        return (CaptureOutcome(
                            image: img,
                            appName: matchedWin.owningApplication?.applicationName ?? "",
                            windowTitle: (matchedWin.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                            shareMode: "local_window",
                            presenterHint: localInfo.label,
                            precomputedOcr: nil
                        ), nil)
                    } else if !localShareDetected {
                        return (nil, err ?? "shared window capture failed")
                    }
                }
                if let matchedDisp = content.displays.first(where: { framesClose(bf, $0.frame, tol: 30.0) }) {
                    let (maybeImg, _) = await captureSharedDisplaySCImage(display: matchedDisp, content: content)
                    if let img = maybeImg {
                        return (CaptureOutcome(
                            image: img,
                            appName: "Bildschirm",
                            windowTitle: "Geteilter Bildschirm",
                            shareMode: "local_display",
                            presenterHint: localInfo.label,
                            precomputedOcr: nil
                        ), nil)
                    }
                }
            }

            if localShareDetected {
                let nonMeetingFront = eligible.filter { win in
                    guard win.windowLayer == 0, win.owningApplication?.processID == frontPID else { return false }
                    let bid = (win.owningApplication?.bundleIdentifier ?? "").lowercased()
                    let appLow = (win.owningApplication?.applicationName ?? "").lowercased()
                    let tLow = (win.title ?? "").lowercased()
                    if win.windowID == primaryMeetingWin?.windowID { return false }
                    return !isPrivateOrPasswordWindow(bundleIDLower: bid, appNameLower: appLow, titleLower: tLow)
                        && !matchesMeetingAppToken(bundleIDLower: bid, appNameLower: appLow)
                }.max(by: { ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height) })

                if let target = nonMeetingFront {
                    let (maybeImg, _) = await captureSCWindowImage(targetWin: target, content: content)
                    if let img = maybeImg {
                        return (CaptureOutcome(
                            image: img,
                            appName: target.owningApplication?.applicationName ?? "",
                            windowTitle: (target.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                            shareMode: "local_active_window",
                            presenterHint: localInfo.label,
                            precomputedOcr: nil
                        ), nil)
                    }
                }
            }
        }

        // 2. Remote Screen Share: iterate ranked meeting windows (Document PiP / active Call first,
        //    never capturing an idle Chat/Calendar window when a live Call/PiP window is present).
        let hasNonIdleCandidate = topCandidates.contains { !$0.isExplicitIdleNav }
        var manualFallbackCandidate: (CGImage, String, String)? = nil
        var sawUnchangedFrame = false

        for cand in topCandidates {
            if cand.isExplicitIdleNav && hasNonIdleCandidate {
                continue
            }
            let targetWin = cand.win
            let meetingAX = candidateAX[targetWin.windowID] ?? MeetingShareAXInfo()
            let (maybeImg, _) = await captureSCWindowImage(targetWin: targetWin, content: content)
            guard let rawImg = maybeImg else {
                continue
            }
            let appName = targetWin.owningApplication?.applicationName ?? ""
            let winTitle = (targetWin.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

            let croppedStageImg: CGImage
            if let stageRect = meetingAX.stageRect {
                croppedStageImg = cropWindowImage(rawImg, winFrame: targetWin.frame, stageFrame: stageRect)
            } else if cand.isDocPiP {
                croppedStageImg = cropDocumentPiPChrome(rawImg, winFrame: targetWin.frame)
            } else if cand.isTeamsWebOrPWA {
                croppedStageImg = cropTeamsWebTopChrome(rawImg, winFrame: targetWin.frame)
            } else {
                croppedStageImg = rawImg
            }

            if manualFallbackCandidate == nil && !cand.requiresOriginConfirm {
                manualFallbackCandidate = (croppedStageImg, appName, winTitle)
            }

            if meetingAX.remoteShareActive {
                return (CaptureOutcome(
                    image: croppedStageImg,
                    appName: appName,
                    windowTitle: winTitle,
                    shareMode: "remote_share",
                    presenterHint: meetingAX.presenterHint,
                    precomputedOcr: nil
                ), nil)
            }

            // Fast unchanged-frame check before OCR on active non-idle call/PiP windows:
            // if the stage matches the previously confirmed screen-share dHash, skip OCR entirely.
            if !allowFallback && !cand.isExplicitIdleNav && !cand.requiresOriginConfirm,
               let prevHash = lastDhash, prevHash != 0 {
                let stageDhash = computeDHash64(from: croppedStageImg)
                if stageDhash != 0 && (stageDhash ^ prevHash).nonzeroBitCount < 6 {
                    sawUnchangedFrame = true
                    continue
                }
            }

            // Opaque WebRTC/Metal meeting canvas fallback: confirm via lightweight fast-OCR banner strip
            // (top 22% / bottom 14%) before running expensive full-frame accurate OCR & JPEG encoding.
            let stripInfo = inspectBannerAndCallChromeFast(in: rawImg)
            if let banner = stripInfo.banner {
                return (CaptureOutcome(
                    image: croppedStageImg,
                    appName: appName,
                    windowTitle: winTitle,
                    shareMode: "remote_share",
                    presenterHint: banner,
                    precomputedOcr: nil
                ), nil)
            }

            // Teams Web / Teams PWA / Document PiP fallback:
            // Teams Web auto-hides its "X teilt den Bildschirm" hover bar after ~3s, and Document PiP
            // renders the shared screen without any sharing banner at all. For confirmed active call
            // or Document PiP windows (never idle Chat/Calendar tabs), inspect the cropped stage with
            // fast OCR and accept it when real document/UI content (not just camera name badges) is present.
            let confirmedPiP = cand.isDocPiP
                && (!cand.requiresOriginConfirm || meetingAX.hasActiveCallControls || stripInfo.hasActiveCallChrome || stripInfo.hasMeetingOrigin)
            let confirmedTeamsWebCall = cand.isTeamsWebOrPWA
                && (meetingAX.hasActiveCallControls || stripInfo.hasActiveCallChrome)
            if !cand.isExplicitIdleNav && (confirmedPiP || confirmedTeamsWebCall) {
                let stageFastText = runVisionOCR(on: croppedStageImg, fast: true)
                if hasSubstantialScreenShareText(stageFastText, isDocPiP: cand.isDocPiP) {
                    return (CaptureOutcome(
                        image: croppedStageImg,
                        appName: appName,
                        windowTitle: winTitle,
                        shareMode: "remote_share",
                        presenterHint: meetingAX.presenterHint,
                        precomputedOcr: nil
                    ), nil)
                }
            }
        }

        if let (fbImg, fbApp, fbTitle) = manualFallbackCandidate {
            if allowFallback {
                return (CaptureOutcome(
                    image: fbImg,
                    appName: fbApp,
                    windowTitle: fbTitle,
                    shareMode: "manual_fallback",
                    presenterHint: nil,
                    precomputedOcr: nil
                ), nil)
            }
            if sawUnchangedFrame {
                return (nil, "unchanged_frame")
            }
            return (nil, "no_active_screenshare")
        }

        // 3. No meeting window detected — only capture on explicit manual trigger
        guard allowFallback else {
            return (nil, "no_active_screenshare")
        }

        let frontCandidates = eligible.filter { win in
            guard win.windowLayer == 0, win.owningApplication?.processID == frontPID else { return false }
            let bid = (win.owningApplication?.bundleIdentifier ?? "").lowercased()
            let appLow = (win.owningApplication?.applicationName ?? "").lowercased()
            let tLow = (win.title ?? "").lowercased()
            return !isPrivateOrPasswordWindow(bundleIDLower: bid, appNameLower: appLow, titleLower: tLow)
        }
        var fallbackWin = frontCandidates.max(by: {
            ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height)
        })
        if fallbackWin == nil {
            fallbackWin = eligible.filter { win in
                guard win.windowLayer == 0 else { return false }
                let bid = (win.owningApplication?.bundleIdentifier ?? "").lowercased()
                let appLow = (win.owningApplication?.applicationName ?? "").lowercased()
                let tLow = (win.title ?? "").lowercased()
                if bid == "com.apple.finder" && tLow.isEmpty { return false }
                return !isPrivateOrPasswordWindow(bundleIDLower: bid, appNameLower: appLow, titleLower: tLow)
            }.max(by: {
                ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height)
            })
        }
        guard let fb = fallbackWin else {
            return (nil, "no eligible non-private on-screen window")
        }
        let (maybeImg, err) = await captureSCWindowImage(targetWin: fb, content: content)
        guard let img = maybeImg else {
            return (nil, err ?? "window capture returned nil")
        }
        return (CaptureOutcome(
            image: img,
            appName: fb.owningApplication?.applicationName ?? "",
            windowTitle: (fb.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            shareMode: "manual_fallback",
            presenterHint: nil,
            precomputedOcr: nil
        ), nil)
    } catch {
        return (nil, "SCShareableContent failed: \(error.localizedDescription)")
    }
}

final class CaptureResultBox: @unchecked Sendable {
    private let lock = NSLock()
    private var result: CaptureOutcome? = nil
    private var errorMsg: String? = nil
    private var finished: Bool = false

    func complete(result: CaptureOutcome?, error: String?) {
        lock.lock()
        self.result = result
        self.errorMsg = error
        self.finished = true
        lock.unlock()
    }

    func snapshot() -> (Bool, CaptureOutcome?, String?) {
        lock.lock()
        defer { lock.unlock() }
        return (finished, result, errorMsg)
    }
}

func handleCaptureWindowOCR(
    includeImage: Bool,
    meetingMode: Bool = false,
    preferredApp: String? = nil,
    allowFallback: Bool = false,
    customWords: [String] = [],
    lastDhash: UInt64? = nil
) {
    ensureWindowServerInitialized()

    let box = CaptureResultBox()
    if #available(macOS 13.0, *) {
        Task.detached(priority: .userInitiated) {
            let (res, err): (CaptureOutcome?, String?)
            if meetingMode {
                (res, err) = await captureMeetingWindowSCImage(
                    preferredApp: preferredApp,
                    allowFallback: allowFallback,
                    customWords: customWords,
                    lastDhash: lastDhash
                )
            } else {
                let (rawRes, rawErr) = await captureFrontmostSCImage()
                res = rawRes.map {
                    CaptureOutcome(
                        image: $0.0,
                        appName: $0.1,
                        windowTitle: $0.2,
                        shareMode: nil,
                        presenterHint: nil,
                        precomputedOcr: nil
                    )
                }
                err = rawErr
            }
            box.complete(result: res, error: err)
        }
        let deadline = Date().addingTimeInterval(10.0)
        while Date() < deadline {
            if box.snapshot().0 {
                break
            }
            RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.02))
        }
    } else {
        box.complete(result: nil, error: "macOS 13+ required for ScreenCaptureKit")
    }

    let (done, maybeOutcome, errMsg) = box.snapshot()
    guard let outcome = maybeOutcome else {
        let finalErr = done ? (errMsg ?? "capture returned nil") : "capture timed out after 10s"
        let emptyPayload: [String: Any] = [
            "ok": false,
            "dhash_hex": "0000000000000000",
            "ocr_text": "",
            "app_name": NSNull(),
            "window_title": NSNull(),
            "share_mode": NSNull(),
            "presenter_hint": NSNull(),
            "error": finalErr
        ]
        JSONOut.emit(emptyPayload)
        return
    }
    let img = outcome.image
    let dhash = computeDHash64(from: img)
    if !allowFallback, let prevHash = lastDhash, prevHash != 0, dhash != 0 {
        if (dhash ^ prevHash).nonzeroBitCount < 6 {
            let unchangedPayload: [String: Any] = [
                "ok": false,
                "dhash_u64": dhash,
                "dhash_hex": String(format: "%016llx", dhash),
                "ocr_text": "",
                "app_name": jsonNullable(outcome.appName.isEmpty ? nil : outcome.appName),
                "window_title": jsonNullable(outcome.windowTitle.isEmpty ? nil : outcome.windowTitle),
                "share_mode": jsonNullable(outcome.shareMode),
                "presenter_hint": jsonNullable(outcome.presenterHint),
                "error": "unchanged_frame"
            ]
            JSONOut.emit(unchangedPayload)
            return
        }
    }
    let ocr = outcome.precomputedOcr ?? runVisionOCR(on: img, customWords: customWords)
    let dataURL = includeImage
        ? jpegBase64(from: img, maxWidth: meetingMode ? 1600 : 1280, quality: meetingMode ? 0.82 : 0.80)
        : nil

    let payload: [String: Any] = [
        "ok": true,
        "dhash_u64": dhash,
        "dhash_hex": String(format: "%016llx", dhash),
        "ocr_text": ocr,
        "image_data_url": jsonNullable(dataURL),
        "app_name": jsonNullable(outcome.appName.isEmpty ? nil : outcome.appName),
        "window_title": jsonNullable(outcome.windowTitle.isEmpty ? nil : outcome.windowTitle),
        "share_mode": jsonNullable(outcome.shareMode),
        "presenter_hint": jsonNullable(outcome.presenterHint)
    ]
    JSONOut.emit(payload)
}

func handleClipboard() {
    let pb = NSPasteboard.general
    let types = pb.types?.map { $0.rawValue } ?? []
    let concealed = types.contains("org.nspasteboard.ConcealedType")
        || types.contains("org.nspasteboard.TransientType")
        || types.contains("org.nspasteboard.AutoGeneratedType")
        || types.contains("ai.backtext.VoiceTypingTransient")
        || types.contains("com.agilebits.1password")
        || types.contains("com.bitwarden.desktop")
    let text = concealed ? "" : (pb.string(forType: .string) ?? "")
    let frontApp = NSWorkspace.shared.frontmostApplication
    let frontName = frontApp?.localizedName ?? "macOS"
    let frontBundleID = frontApp?.bundleIdentifier ?? ""
    let payload: [String: Any] = [
        "change_count": pb.changeCount,
        "source_app": frontName,
        "source_bundle_id": frontBundleID,
        "text": text,
        "is_concealed": concealed
    ]
    JSONOut.emit(payload)
}

func extractConferenceURL(from texts: [String?]) -> String? {
    let joined = texts.compactMap { $0 }.joined(separator: " ")
    let patterns = [
        "https://[a-zA-Z0-9.-]*zoom\\.us/j/[0-9a-zA-Z?=&_-]+",
        "https://meet\\.google\\.com/[a-z-]+",
        "https://teams\\.microsoft\\.com/l/meetup-join/[^\\s\"<>]+"
    ]
    for pat in patterns {
        if let regex = try? NSRegularExpression(pattern: pat),
           let match = regex.firstMatch(in: joined, range: NSRange(joined.startIndex..., in: joined)),
           let range = Range(match.range, in: joined) {
            return String(joined[range])
        }
    }
    return nil
}

func handleCalendar() {
    let store = EKEventStore()
    let status = EKEventStore.authorizationStatus(for: .event)
    let authorized: Bool
    if #available(macOS 14.0, *) {
        authorized = (status == .fullAccess || status == .authorized)
    } else {
        authorized = (status == .authorized)
    }
    guard authorized else {
        JSONOut.emit(["authorized": false, "events": []])
        return
    }

    let now = Date()
    let start = now.addingTimeInterval(-1800)
    let end = now.addingTimeInterval(86400)
    let pred = store.predicateForEvents(withStart: start, end: end, calendars: nil)
    let events = store.events(matching: pred).filter { !$0.isAllDay }
    let iso = ISO8601DateFormatter()

    let mapped: [[String: Any]] = events.prefix(25).map { ev in
        let attendees: [[String: String]] = (ev.attendees ?? []).map { att in
            let email = att.url.absoluteString.replacingOccurrences(of: "mailto:", with: "")
            return ["name": att.name ?? email, "email": email]
        }
        let confURL = extractConferenceURL(from: [ev.url?.absoluteString, ev.location, ev.notes])
        return [
            "event_id": ev.eventIdentifier ?? UUID().uuidString,
            "title": ev.title ?? "Meeting",
            "starts_at": iso.string(from: ev.startDate),
            "ends_at": iso.string(from: ev.endDate),
            "conference_url": jsonNullable(confURL),
            "attendees": attendees,
            "description": jsonNullable(ev.notes),
            "location": jsonNullable(ev.location)
        ]
    }
    JSONOut.emit(["authorized": true, "events": mapped])
}

func mono16kWavHeader(dataSize: UInt32) -> Data {
    var data = Data()
    let sampleRate: UInt32 = 16000
    let numChannels: UInt16 = 1
    let bitsPerSample: UInt16 = 16
    let chunkSize = 36 + dataSize
    let byteRate = sampleRate * UInt32(numChannels) * UInt32(bitsPerSample / 8)
    let blockAlign = numChannels * (bitsPerSample / 8)

    func appendLE<T: FixedWidthInteger>(_ val: T) {
        var le = val.littleEndian
        data.append(Data(bytes: &le, count: MemoryLayout<T>.size))
    }

    data.append("RIFF".data(using: .ascii)!)
    appendLE(chunkSize)
    data.append("WAVE".data(using: .ascii)!)
    data.append("fmt ".data(using: .ascii)!)
    appendLE(UInt32(16))
    appendLE(UInt16(1)) // PCM
    appendLE(numChannels)
    appendLE(sampleRate)
    appendLE(byteRate)
    appendLE(blockAlign)
    appendLE(bitsPerSample)
    data.append("data".data(using: .ascii)!)
    appendLE(dataSize)
    return data
}

func writeMono16kWav(samples: [Int16], to path: String) throws {
    let sampleCount: Int = samples.count
    var data = mono16kWavHeader(dataSize: UInt32(sampleCount * 2))
    if sampleCount > 0 {
        samples.withUnsafeBufferPointer { buf in
            if let base = buf.baseAddress {
                data.append(UnsafeBufferPointer(start: UnsafeRawPointer(base).assumingMemoryBound(to: UInt8.self), count: sampleCount * 2))
            }
        }
    }
    try data.write(to: URL(fileURLWithPath: path))
}

func computeRmsNormalized(_ samples: UnsafeBufferPointer<Int16>) -> Double {
    let n: Int = samples.count
    if n == 0 { return 0.0 }
    var sumSq: Double = 0.0
    for s in samples {
        let f = Double(s) / 32768.0
        sumSq += f * f
    }
    let rms = sqrt(sumSq / Double(n))
    return min(1.0, rms * 3.5)
}

func computeRmsNormalized(_ samples: [Int16]) -> Double {
    return samples.withUnsafeBufferPointer { computeRmsNormalized($0) }
}

/// Raises a microphone that is far too quiet, as it is while a call app such as FaceTime runs.
/// Without it speech stays below the fixed speech thresholds and the meeting transcript stays empty.
///
/// Only sound that stands out from the background noise counts as speech and sets the gain, so a
/// silent room is not turned up. A microphone with normal speech level is left unchanged.
final class QuietMicGain {
    private static let speechTarget: Float = 0.02
    private static let maxGain: Float = 32.0
    private var noiseFloor: Float = 0.0
    private var speechLevel: Float = 0.0
    private var gain: Float = 1.0

    func apply(to data: UnsafeMutablePointer<Float>, frames: Int, sampleRate: Double) {
        guard frames > 0 else { return }
        var sumSq: Float = 0.0
        var peak: Float = 0.0
        for i in 0..<frames {
            sumSq += data[i] * data[i]
            peak = max(peak, abs(data[i]))
        }
        let rms = sqrtf(sumSq / Float(frames))
        guard rms > 0.0 else { return }
        let seconds = Float(Double(frames) / sampleRate)
        if noiseFloor == 0.0 {
            // If speech starts right away, the first short pause corrects this.
            noiseFloor = rms
        } else if rms < noiseFloor {
            noiseFloor = rms
        } else {
            noiseFloor += (rms - noiseFloor) * min(1.0, seconds / 20.0)
        }
        if rms >= max(0.0002, noiseFloor * 4.0) {
            let release = min(1.0, seconds / 3.0)
            speechLevel = rms > speechLevel ? rms : speechLevel + (rms - speechLevel) * release
        }
        var target: Float = 1.0
        if speechLevel > 0.0 {
            target = min(QuietMicGain.maxGain, max(1.0, QuietMicGain.speechTarget / speechLevel))
        }
        target = max(1.0, min(target, 0.9 / max(peak, 0.0001)))
        let start = gain
        gain = target
        guard start > 1.0 || target > 1.0 else { return }
        for i in 0..<frames {
            let g = start + (target - start) * Float(i + 1) / Float(frames)
            data[i] = max(-1.0, min(1.0, data[i] * g))
        }
    }
}

/// Turns microphone buffers of any channel count into 16 kHz mono samples.
///
/// While FaceTime or another call app uses voice processing, macOS hands every other app the
/// microphone with several channels (3 during FaceTime on a MacBook Pro). `AVAudioConverter` turns
/// those into digital silence, so exactly one channel is taken before converting.
final class MicDownmixer {
    private static let targetFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true)
    private var monoFormat: AVAudioFormat?
    private var converter: AVAudioConverter?
    private var channel: Int = 0
    private let gain: QuietMicGain?
    /// `false` while the microphone delivers nothing but digital zeros. Quiet sound counts as sound.
    private(set) var hadSignal: Bool = false

    init(raisesQuietSound: Bool = true) {
        gain = raisesQuietSound ? QuietMicGain() : nil
    }

    private func peak(_ data: UnsafeMutablePointer<Float>, frames: Int, step: Int) -> Float {
        var result: Float = 0.0
        for i in 0..<frames {
            result = max(result, abs(data[i * step]))
        }
        return result
    }

    /// The first channel, unless it is completely dead. Later ones can hold the other side of the call.
    private func selectChannel(_ buf: AVAudioPCMBuffer, _ channels: UnsafePointer<UnsafeMutablePointer<Float>>) {
        let count = Int(buf.format.channelCount)
        let frames = Int(buf.frameLength)
        if channel >= count {
            channel = 0
        }
        guard count > 1, peak(channels[channel], frames: frames, step: buf.stride) == 0.0 else { return }
        for k in 0..<count where peak(channels[k], frames: frames, step: buf.stride) >= 0.001 {
            channel = k
            return
        }
    }

    func convert(_ buf: AVAudioPCMBuffer) -> [Int16] {
        let frames = Int(buf.frameLength)
        let rate = buf.format.sampleRate
        guard frames > 0, rate > 0, let channels = buf.floatChannelData, let target = MicDownmixer.targetFormat else { return [] }
        if monoFormat?.sampleRate != rate {
            monoFormat = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false)
            converter = monoFormat.flatMap { AVAudioConverter(from: $0, to: target) }
        }
        selectChannel(buf, channels)
        guard let mono = monoFormat, let conv = converter,
              let input = AVAudioPCMBuffer(pcmFormat: mono, frameCapacity: buf.frameLength),
              let inputData = input.floatChannelData?[0],
              let output = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: AVAudioFrameCount(Double(frames) * 16000.0 / rate) + 64) else { return [] }
        let source = channels[channel]
        let step = buf.stride
        hadSignal = peak(source, frames: frames, step: step) > 0.0
        for i in 0..<frames {
            inputData[i] = source[i * step]
        }
        input.frameLength = buf.frameLength
        gain?.apply(to: inputData, frames: frames, sampleRate: rate)

        var consumed = false
        var err: NSError?
        conv.convert(to: output, error: &err) { _, outStatus in
            if consumed {
                outStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            outStatus.pointee = .haveData
            return input
        }
        guard err == nil, let ptr = output.int16ChannelData?[0] else { return [] }
        return Array(UnsafeBufferPointer(start: ptr, count: Int(output.frameLength)))
    }
}

/// CI check without a microphone: a tone on one channel must survive, whatever the channel count.
func handleSelfTestMicDownmix() {
    for (channelCount, toneChannel) in [(1, 0), (2, 1), (3, 0), (9, 0), (9, 2)] {
        guard let layout = AVAudioChannelLayout(layoutTag: kAudioChannelLayoutTag_DiscreteInOrder | UInt32(channelCount)),
              let buf = AVAudioPCMBuffer(
                pcmFormat: AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48000, interleaved: false, channelLayout: layout),
                frameCapacity: 4800),
              let channels = buf.floatChannelData else {
            JSONOut.emit(["ok": false, "error": "no \(channelCount)-channel buffer"])
            exit(1)
        }
        buf.frameLength = 4800
        for k in 0..<channelCount {
            for i in 0..<4800 {
                channels[k][i] = k == toneChannel ? 0.5 * sinf(Float(i) * 0.0576) : 0.0
            }
        }
        // For the log: what the converter alone would have made of it.
        var plainPeak = -1
        if let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
           let plain = AVAudioConverter(from: buf.format, to: target),
           let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: 2000) {
            var used = false
            plain.convert(to: out, error: nil) { _, status in
                status.pointee = used ? .noDataNow : .haveData
                defer { used = true }
                return used ? nil : buf
            }
            if let ptr = out.int16ChannelData?[0] {
                plainPeak = UnsafeBufferPointer(start: ptr, count: Int(out.frameLength)).map { abs(Int($0)) }.max() ?? 0
            }
        }
        let samples = MicDownmixer().convert(buf)
        let peak = samples.map { abs(Int($0)) }.max() ?? 0
        // The resampler holds back the first ~15 ms of 100 ms until more audio arrives.
        if samples.count < 1200 || peak < 12000 {
            JSONOut.emit(["ok": false, "channels": channelCount, "samples": samples.count, "peak": peak])
            exit(1)
        }
        JSONOut.emit(["ok": true, "channels": channelCount, "tone_channel": toneChannel, "peak": peak, "peak_without_downmix": plainPeak])
    }

    // 6 s of 0.3 s "words" with 0.2 s pauses over constant background noise.
    func loudestLevel(speech: Float, noise: Float) -> Double {
        let gain = QuietMicGain()
        var loudest = 0.0
        var seed: UInt32 = 1
        for block in 0..<600 {
            var data = [Float](repeating: 0.0, count: 480)
            let speaking = block % 50 >= 20
            for i in 0..<480 {
                seed = seed &* 1_664_525 &+ 1_013_904_223
                let random = Float(seed >> 16) / 32768.0 - 1.0
                data[i] = noise * random + (speaking ? speech * sinf(Float(i) * 0.0576) : 0.0)
            }
            data.withUnsafeMutableBufferPointer { gain.apply(to: $0.baseAddress!, frames: 480, sampleRate: 48000) }
            if block >= 300 {
                loudest = max(loudest, computeRmsNormalized(data.map { Int16($0 * 32767.0) }))
            }
        }
        return loudest
    }
    let mixed = mixAlignedAtEnd([1, 2, 30_000], [5, 10_000]) == [1, 7, 32_767] && mixAlignedAtEnd([3], [1, 1]) == [1, 4]
    if !mixed {
        JSONOut.emit(["ok": false, "error": "mixAlignedAtEnd"])
        exit(1)
    }

    let quietSpeech = loudestLevel(speech: 0.002, noise: 0.00005)
    let normalSpeech = loudestLevel(speech: 0.1, noise: 0.001)
    let emptyRoom = loudestLevel(speech: 0.0, noise: 0.001)
    // 0.032 is the speech threshold of meetings, 0.015 the one for any sound at all.
    let gainOk = quietSpeech >= 0.05 && abs(normalSpeech - 0.2475) < 0.02 && emptyRoom < 0.015
    JSONOut.emit(["ok": gainOk, "quiet_speech": quietSpeech, "normal_speech": normalSpeech, "empty_room": emptyRoom])
    if !gainOk {
        exit(1)
    }
}

final class ContinuousMicRecorder {
    private var engine = AVAudioEngine()
    private let lock = NSLock()
    private var buffer: [Int16] = []
    private var latestRms: Double = 0.0
    private var peakRmsSinceCheck: Double = 0.0
    private var tapInstalled: Bool = false
    private var tapFrames: AVAudioFrameCount = 512
    private var heardSignal: Bool = false
    private var captureStartedAt = Date.distantPast
    private var lastRestartAt = Date.distantPast
    private var lastSignalAt = Date.distantPast
    private var silentLimit: TimeInterval = 1.5
    private(set) var isRunning: Bool = false
    private(set) var errorMessage: String? = nil

    init() {
        buffer.reserveCapacity(16_000 * 15)
    }

    /// An engine keeps the input device and format it first saw. After a device change or a long
    /// idle time it can report "running" and still deliver nothing, so it is never reused.
    private func replaceEngine() {
        if tapInstalled {
            engine.inputNode.removeTap(onBus: 0)
            tapInstalled = false
        }
        engine.stop()
        engine = AVAudioEngine()
    }

    /// Pre-allocates the CoreAudio graph without opening the microphone or lighting the orange mic indicator.
    func prepare() {
        let auth = AVCaptureDevice.authorizationStatus(for: .audio)
        guard auth == .authorized else { return }
        if isRunning { return }
        replaceEngine()
        _ = engine.inputNode.outputFormat(forBus: 0)
        engine.prepare()
    }

    func start(bufferSize: AVAudioFrameCount = 512) {
        let auth = AVCaptureDevice.authorizationStatus(for: .audio)
        if auth == .denied || auth == .restricted {
            errorMessage = "Mikrofon-Berechtigung in macOS Systemeinstellungen nicht erteilt."
            return
        }
        if isRunning {
            stop()
        }
        lock.lock()
        buffer.removeAll(keepingCapacity: true)
        latestRms = 0.0
        peakRmsSinceCheck = 0.0
        heardSignal = false
        lock.unlock()
        tapFrames = bufferSize
        silentLimit = 1.5
        lastRestartAt = Date.distantPast
        beginCapture()
    }

    /// Opens the microphone on a fresh engine. Samples recorded so far stay in the buffer.
    private func beginCapture() {
        replaceEngine()
        isRunning = false
        captureStartedAt = Date()

        // NOTE: Never enable `input.setVoiceProcessingEnabled(true)` here!
        // Apple's VoiceProcessingIO aggressively ducks all other macOS system audio (-12 to -24 dB)
        // and downgrades Bluetooth headsets. Speaker bleed is handled purely in Rust DSP + Post-STT
        // against the synchronized ScreenCaptureKit reference stream without touching playback volume.
        let input = engine.inputNode
        let inputFmt = input.outputFormat(forBus: 0)
        if inputFmt.sampleRate <= 0 || inputFmt.channelCount == 0 {
            errorMessage = "Kein aktives Mikrofon-Eingabegerät gefunden."
            return
        }
        let downmixer = MicDownmixer()

        // Low-latency 512-frame tap (~10.6ms at 48kHz) for Voice Typing, or 2048-frame tap (~42.6ms)
        // for long meetings (4x fewer audio thread wakeups) with zero intermediate Array allocations.
        input.installTap(onBus: 0, bufferSize: tapFrames, format: nil) { [weak self] pcmBuf, _ in
            guard let self = self else { return }
            let samples = downmixer.convert(pcmBuf)
            guard !samples.isEmpty else { return }
            let rms = computeRmsNormalized(samples)
            self.lock.lock()
            self.buffer.append(contentsOf: samples)
            self.latestRms = rms
            if downmixer.hadSignal {
                self.heardSignal = true
                self.lastSignalAt = Date()
            }
            if rms > self.peakRmsSinceCheck {
                self.peakRmsSinceCheck = rms
            }
            self.lock.unlock()
        }
        tapInstalled = true

        do {
            try engine.start()
            isRunning = true
            errorMessage = nil
        } catch {
            if tapInstalled {
                engine.inputNode.removeTap(onBus: 0)
                tapInstalled = false
            }
            errorMessage = "Mikrofon-Start fehlgeschlagen: \(error.localizedDescription)"
            isRunning = false
        }
    }

    func stop() {
        if tapInstalled {
            engine.inputNode.removeTap(onBus: 0)
            tapInstalled = false
        }
        if isRunning {
            engine.stop()
            isRunning = false
        }
        captureStartedAt = Date.distantPast
    }

    /// `false` while only digital silence or nothing at all arrived. A real microphone always
    /// delivers some noise.
    func hasHeardSignal() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return heardSignal
    }

    /// Call regularly while recording. Reopens the microphone when macOS stopped the engine (e.g.
    /// another input device, or a call that starts) and when only digital silence arrives: after
    /// 1.5 s at the start (Bluetooth needs that long), 5 s later on, then ever less often.
    func keepAlive() {
        let now = Date()
        guard captureStartedAt != Date.distantPast, now.timeIntervalSince(lastRestartAt) >= 0.5 else { return }
        lock.lock()
        let heard = heardSignal
        let silentSince = max(lastSignalAt, captureStartedAt)
        lock.unlock()
        let silent = now.timeIntervalSince(silentSince) >= (heard ? max(5.0, silentLimit) : silentLimit)
        guard !engine.isRunning || silent else { return }
        if silent {
            silentLimit = min(60.0, silentLimit * 2.0)
        }
        beginCapture()
        lastRestartAt = Date()
    }

    func currentRms() -> Double {
        lock.lock()
        defer { lock.unlock() }
        return latestRms
    }

    func takePeakRms() -> Double {
        lock.lock()
        let p = peakRmsSinceCheck
        peakRmsSinceCheck = 0.0
        lock.unlock()
        return p
    }

    func sampleCount() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return buffer.count
    }

    func drainSamples() -> [Int16] {
        lock.lock()
        let out = buffer
        buffer.removeAll(keepingCapacity: true)
        lock.unlock()
        return out
    }

    func snapshotSamples(maxTailSamples: Int = 320_000) -> [Int16] {
        lock.lock()
        let count = buffer.count
        let out: [Int16]
        if count <= maxTailSamples {
            out = buffer
        } else {
            out = Array(buffer[(count - maxTailSamples)..<count])
        }
        lock.unlock()
        return out
    }
}

@available(macOS 13.0, *)
final class SystemAudioCollector: NSObject, SCStreamOutput {
    private let lock = NSLock()
    private var samples: [Int16] = []
    private var latestRms: Double = 0.0

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, sampleBuffer.isValid else { return }
        guard let blockBuf = CMSampleBufferGetDataBuffer(sampleBuffer) else { return }

        var sampleRate: Double = 48000.0
        var channels: Int = 1
        var isNonInterleaved: Bool = false
        if let fmtDesc = CMSampleBufferGetFormatDescription(sampleBuffer),
           let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(fmtDesc) {
            let asbd = asbdPtr.pointee
            if asbd.mSampleRate > 1000.0 {
                sampleRate = asbd.mSampleRate
            }
            channels = max(1, Int(asbd.mChannelsPerFrame))
            isNonInterleaved = (asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0
        }

        var totalLen = 0
        var dataPtr: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(blockBuf, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: &totalLen, dataPointerOut: &dataPtr) == kCMBlockBufferNoErr,
              let ptr = dataPtr else { return }

        let floatCount = totalLen / MemoryLayout<Float>.size
        let floatPtr = UnsafeRawPointer(ptr).assumingMemoryBound(to: Float.self)
        let decimate = max(1, Int(round(sampleRate / 16000.0)))
        let frameCount = floatCount / channels
        let strideStep = isNonInterleaved ? decimate : (decimate * channels)

        var chunk: [Int16] = []
        chunk.reserveCapacity(max(1, frameCount / decimate))
        var i = 0
        let limit = isNonInterleaved ? frameCount : floatCount
        while i < limit {
            let sampleVal = floatPtr[i]
            let clamped = max(-1.0, min(1.0, sampleVal))
            chunk.append(Int16(clamped * 32767.0))
            i += strideStep
        }

        let rms = computeRmsNormalized(chunk)
        lock.lock()
        samples.append(contentsOf: chunk)
        latestRms = rms
        lock.unlock()
    }

    func currentRms() -> Double {
        lock.lock()
        defer { lock.unlock() }
        return latestRms
    }

    func drainSamples() -> [Int16] {
        lock.lock()
        let out = samples
        samples.removeAll(keepingCapacity: true)
        lock.unlock()
        return out
    }

    func snapshot() -> [Int16] {
        lock.lock()
        defer { lock.unlock() }
        return samples
    }
}

/// Whether macOS lets this app record system audio through a tap. There is no public API for it, and
/// without the permission a tap delivers zeros and no error. `nil` when macOS does not say.
func systemAudioRecordingAllowed() -> Bool? {
    typealias Preflight = @convention(c) (CFString, CFDictionary?) -> Int32
    guard let tcc = dlopen("/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC", RTLD_NOW),
          let symbol = dlsym(tcc, "TCCAccessPreflight") else { return nil }
    let preflight = unsafeBitCast(symbol, to: Preflight.self)
    return preflight("kTCCServiceAudioCapture" as CFString, nil) == 0
}

/// The other side of FaceTime and iPhone calls.
///
/// ScreenCaptureKit only hears apps. These calls are played by system processes, so its track stays
/// digitally silent. A Core Audio tap on exactly those processes adds the missing sound and hears
/// nothing else. macOS asks once for permission (`NSAudioCaptureUsageDescription`); without it the
/// tap runs, but delivers zeros.
@available(macOS 14.2, *)
final class CallAudioTap {
    private static let callProcesses: Set<String> = ["com.apple.avconferenced", "com.apple.telephonyutilities.callservicesd"]

    private let lock = NSLock()
    private var samples: [Int16] = []
    private var latestRms: Double = 0.0
    private var heardSignal: Bool = false
    private var gotBuffers: Bool = false
    private var permissionMissing: Bool = false
    private var lastError: String?
    /// Everything that talks to Core Audio; the permission prompt may block it.
    private let controlQueue = DispatchQueue(label: "ai.backtext.call-tap.control")
    private let ioQueue = DispatchQueue(label: "ai.backtext.call-tap.io", qos: .userInitiated)
    private var updatePending: Bool = false

    // Only used on controlQueue.
    private var tappedProcesses: [AudioObjectID] = []
    private var tapID = AudioObjectID(kAudioObjectUnknown)
    private var deviceID = AudioObjectID(kAudioObjectUnknown)
    private var procID: AudioDeviceIOProcID?
    private var startedAt = Date.distantPast
    private var retryDelay: TimeInterval = 15.0

    /// Call regularly while recording: follows the start and the end of calls.
    func update() {
        lock.lock()
        let busy = updatePending
        updatePending = true
        lock.unlock()
        guard !busy else { return }
        controlQueue.async { [weak self] in
            guard let self = self else { return }
            self.followCalls()
            self.lock.lock()
            self.updatePending = false
            self.lock.unlock()
        }
    }

    func stop() {
        // Never wait for an unanswered permission prompt; the process ends soon anyway.
        let done = DispatchSemaphore(value: 0)
        controlQueue.async {
            self.tearDown()
            done.signal()
        }
        _ = done.wait(timeout: .now() + 1)
    }

    func currentRms() -> Double {
        lock.lock()
        defer { lock.unlock() }
        return latestRms
    }

    func drainSamples() -> [Int16] {
        lock.lock()
        defer { lock.unlock() }
        let out = samples
        samples.removeAll(keepingCapacity: true)
        return out
    }

    /// `off`, `waiting` (no buffer yet), `silent` (only zeros), `denied`, `running` or the error.
    func status() -> String {
        lock.lock()
        defer { lock.unlock() }
        if let error = lastError { return error }
        if heardSignal { return "running" }
        guard startedFlag else { return "off" }
        if permissionMissing { return "denied" }
        return gotBuffers ? "silent" : "waiting"
    }

    /// What the user should know while the other side is missing.
    func problem() -> String? {
        lock.lock()
        defer { lock.unlock() }
        if heardSignal { return nil }
        if let error = lastError { return "Die Gegenseite des Anrufs wird nicht aufgenommen (\(error))." }
        guard startedFlag && permissionMissing else { return nil }
        return "Die Gegenseite des Anrufs fehlt. Erlaube backtext die Aufnahme von Systemton unter Systemeinstellungen → Datenschutz & Sicherheit → Bildschirm- & Systemaudioaufnahme."
    }
    private var startedFlag: Bool = false

    private func followCalls() {
        let active = CallAudioTap.activeCallProcesses()
        if active.isEmpty {
            if !tappedProcesses.isEmpty {
                tearDown()
            }
            retryDelay = 15.0
            return
        }
        lock.lock()
        let heard = heardSignal
        let wasMissing = permissionMissing
        lock.unlock()
        let isMissing = !heard && systemAudioRecordingAllowed() == false
        // A tap from before the permission was granted keeps delivering zeros.
        let retry = !heard && ((wasMissing && !isMissing) || Date().timeIntervalSince(startedAt) >= retryDelay)
        guard active != tappedProcesses || retry else {
            lock.lock()
            permissionMissing = isMissing
            lock.unlock()
            return
        }
        if retry {
            retryDelay = min(120.0, retryDelay * 2.0)
        }
        tearDown()
        let error = setUp(CATapDescription(monoMixdownOfProcesses: active))
        if error != nil {
            tearDown()
        }
        tappedProcesses = active
        startedAt = Date()
        // Asked again: starting the tap may have shown the permission prompt.
        let stillMissing = systemAudioRecordingAllowed() == false
        lock.lock()
        permissionMissing = stillMissing
        lastError = error
        startedFlag = error == nil
        lock.unlock()
    }

    private static func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        return AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }

    static func activeCallProcesses() -> [AudioObjectID] {
        let system = AudioObjectID(kAudioObjectSystemObject)
        var listAddr = address(kAudioHardwarePropertyProcessObjectList)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(system, &listAddr, 0, nil, &size) == noErr, size > 0 else { return [] }
        var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(system, &listAddr, 0, nil, &size, &ids) == noErr else { return [] }
        ids = Array(ids.prefix(Int(size) / MemoryLayout<AudioObjectID>.size))
        return ids.filter { id in
            var running: UInt32 = 0
            var runningSize = UInt32(MemoryLayout<UInt32>.size)
            var runningAddr = address(kAudioProcessPropertyIsRunning)
            guard AudioObjectGetPropertyData(id, &runningAddr, 0, nil, &runningSize, &running) == noErr, running != 0 else { return false }
            var bundle: Unmanaged<CFString>?
            var bundleSize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
            var bundleAddr = address(kAudioProcessPropertyBundleID)
            guard AudioObjectGetPropertyData(id, &bundleAddr, 0, nil, &bundleSize, &bundle) == noErr,
                  let name = bundle?.takeRetainedValue() as String? else { return false }
            return callProcesses.contains(name.lowercased())
        }.sorted()
    }

    /// For `probe-call-audio`: one fixed tap, without following calls.
    func startProbe(_ description: CATapDescription) {
        controlQueue.async {
            let error = self.setUp(description)
            self.lock.lock()
            self.lastError = error
            self.startedFlag = error == nil
            self.permissionMissing = systemAudioRecordingAllowed() == false
            self.lock.unlock()
        }
    }

    private func setUp(_ description: CATapDescription) -> String? {
        description.uuid = UUID()
        description.isPrivate = true
        description.muteBehavior = .unmuted
        var status = AudioHardwareCreateProcessTap(description, &tapID)
        guard status == noErr else { return "Anruf-Ton: Tap \(status)" }

        let config: [String: Any] = [
            kAudioAggregateDeviceNameKey: "backtext call audio",
            kAudioAggregateDeviceUIDKey: "ai.backtext.call-audio.\(UUID().uuidString)",
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceTapAutoStartKey: false,
            kAudioAggregateDeviceTapListKey: [[
                kAudioSubTapUIDKey: description.uuid.uuidString,
                kAudioSubTapDriftCompensationKey: true
            ]]
        ]
        status = AudioHardwareCreateAggregateDevice(config as CFDictionary, &deviceID)
        guard status == noErr else { return "Anruf-Ton: Gerät \(status)" }

        var asbd = AudioStreamBasicDescription()
        var asbdSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        var formatAddr = CallAudioTap.address(kAudioTapPropertyFormat)
        status = AudioObjectGetPropertyData(tapID, &formatAddr, 0, nil, &asbdSize, &asbd)
        guard status == noErr else { return "Anruf-Ton: Format \(status)" }
        // The device, not the tap, sets the real rate (e.g. 16 kHz with a Bluetooth headset).
        var rate: Float64 = 0.0
        var rateSize = UInt32(MemoryLayout<Float64>.size)
        var rateAddr = CallAudioTap.address(kAudioDevicePropertyNominalSampleRate)
        if AudioObjectGetPropertyData(deviceID, &rateAddr, 0, nil, &rateSize, &rate) == noErr, rate > 1000.0 {
            asbd.mSampleRate = rate
        }
        guard let format = AVAudioFormat(streamDescription: &asbd) else { return "Anruf-Ton: Format unbekannt" }

        let converter = MicDownmixer(raisesQuietSound: false)
        status = AudioDeviceCreateIOProcIDWithBlock(&procID, deviceID, ioQueue) { [weak self] _, input, _, _, _ in
            guard let self = self,
                  let buffer = AVAudioPCMBuffer(pcmFormat: format, bufferListNoCopy: input, deallocator: nil) else { return }
            let converted = converter.convert(buffer)
            guard !converted.isEmpty else { return }
            let rms = computeRmsNormalized(converted)
            self.lock.lock()
            self.samples.append(contentsOf: converted)
            self.latestRms = rms
            self.gotBuffers = true
            if converter.hadSignal {
                self.heardSignal = true
            }
            self.lock.unlock()
        }
        guard status == noErr, let proc = procID else { return "Anruf-Ton: Aufnahme \(status)" }
        status = AudioDeviceStart(deviceID, proc)
        return status == noErr ? nil : "Anruf-Ton: Start \(status)"
    }

    private func tearDown() {
        if let proc = procID {
            AudioDeviceStop(deviceID, proc)
            AudioDeviceDestroyIOProcID(deviceID, proc)
            procID = nil
        }
        if deviceID != AudioObjectID(kAudioObjectUnknown) {
            AudioHardwareDestroyAggregateDevice(deviceID)
            deviceID = AudioObjectID(kAudioObjectUnknown)
        }
        if tapID != AudioObjectID(kAudioObjectUnknown) {
            AudioHardwareDestroyProcessTap(tapID)
            tapID = AudioObjectID(kAudioObjectUnknown)
        }
        tappedProcesses = []
        lock.lock()
        latestRms = 0.0
        heardSignal = false
        gotBuffers = false
        permissionMissing = false
        startedFlag = false
        lastError = nil
        lock.unlock()
    }
}

/// Diagnosis during a FaceTime call: does the tap still hear the other side once the microphone and
/// ScreenCaptureKit record as well? Prints levels only, records nothing to disk.
@available(macOS 14.2, *)
func handleProbeCallAudio(seconds: Double) {
    let processes = CallAudioTap.activeCallProcesses()
    guard !processes.isEmpty else {
        JSONOut.emit(["error": "no call"])
        return
    }
    func newTap() -> CallAudioTap {
        let tap = CallAudioTap()
        tap.startProbe(CATapDescription(monoMixdownOfProcesses: processes))
        return tap
    }
    func measure(_ step: String, _ tap: CallAudioTap) {
        Thread.sleep(forTimeInterval: 1.0)
        _ = tap.drainSamples()
        Thread.sleep(forTimeInterval: seconds)
        let samples = tap.drainSamples()
        let window = 1600
        let levels = stride(from: 0, to: samples.count - window, by: window).map {
            computeRmsNormalized(Array(samples[$0..<($0 + window)]))
        }
        JSONOut.emit([
            "step": step,
            "status": tap.status(),
            "seconds": Double(samples.count) / 16000.0,
            "loudest": levels.max() ?? 0.0,
            "speech_share": levels.isEmpty ? 0.0 : Double(levels.filter { $0 >= 0.005 }.count) / Double(levels.count)
        ])
    }

    var tap = newTap()
    measure("1 tap", tap)

    let mic = ContinuousMicRecorder()
    mic.start(bufferSize: 2048)
    measure("2 tap, then mic", tap)
    tap.stop()
    tap = newTap()
    measure("3 mic, then tap", tap)

    var stream: SCStream?
    let collector = SystemAudioCollector()
    let started = DispatchSemaphore(value: 0)
    Task {
        if let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false),
           let display = content.displays.first {
            let cfg = SCStreamConfiguration()
            cfg.capturesAudio = true
            cfg.excludesCurrentProcessAudio = true
            cfg.sampleRate = 48000
            cfg.channelCount = 1
            cfg.width = 2
            cfg.height = 2
            cfg.minimumFrameInterval = CMTime(value: 5, timescale: 1)
            cfg.showsCursor = false
            cfg.queueDepth = 3
            let filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
            let candidate = SCStream(filter: filter, configuration: cfg, delegate: nil)
            try? candidate.addStreamOutput(collector, type: .audio, sampleHandlerQueue: DispatchQueue(label: "ai.backtext.sck.probe"))
            if (try? await candidate.startCapture()) != nil {
                stream = candidate
            }
        }
        started.signal()
    }
    _ = started.wait(timeout: .now() + 4)
    JSONOut.emit(["screen_capture": stream != nil])
    measure("4 mic, tap, then screen", tap)
    tap.stop()
    tap = newTap()
    measure("5 mic, screen, then tap", tap)

    mic.stop()
    tap.stop()
    tap = newTap()
    measure("6 screen, then tap", tap)
    if let running = stream {
        let stopped = DispatchSemaphore(value: 0)
        Task {
            try? await running.stopCapture()
            stopped.signal()
        }
        _ = stopped.wait(timeout: .now() + 2)
    }
    tap.stop()
    tap = newTap()
    measure("7 tap", tap)
    tap.stop()
}

/// Adds `extra` to `base`. Both run up to now, so they are aligned at the end.
func mixAlignedAtEnd(_ base: [Int16], _ extra: [Int16]) -> [Int16] {
    var out = base.count >= extra.count ? base : [Int16](repeating: 0, count: extra.count - base.count) + base
    let offset = out.count - extra.count
    for i in 0..<extra.count {
        out[offset + i] = Int16(clamping: Int(out[offset + i]) + Int(extra[i]))
    }
    return out
}

func recordMicrophoneSamples(durationSecs: Double) -> [Int16] {
    let rec = ContinuousMicRecorder()
    rec.start(bufferSize: 2048)
    guard rec.isRunning else { return [] }
    Thread.sleep(forTimeInterval: durationSecs)
    rec.stop()
    return rec.drainSamples()
}

func handleRecordDualAudio(outDir: String, seconds: Double) {
    try? FileManager.default.createDirectory(atPath: outDir, withIntermediateDirectories: true)
    let micPath = (outDir as NSString).appendingPathComponent("mic.wav")
    let sysPath = (outDir as NSString).appendingPathComponent("system.wav")

    var micSamples: [Int16] = []
    var sysSamples: [Int16] = []
    let group = DispatchGroup()

    group.enter()
    DispatchQueue.global(qos: .userInitiated).async {
        micSamples = recordMicrophoneSamples(durationSecs: seconds)
        group.leave()
    }

    if #available(macOS 13.0, *), CGPreflightScreenCaptureAccess() {
        group.enter()
        Task {
            do {
                let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
                if let display = content.displays.first {
                    let filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
                    let cfg = SCStreamConfiguration()
                    cfg.capturesAudio = true
                    cfg.excludesCurrentProcessAudio = true
                    cfg.sampleRate = 48000
                    cfg.channelCount = 1
                    cfg.width = 2
                    cfg.height = 2
                    cfg.minimumFrameInterval = CMTime(value: 5, timescale: 1)
                    cfg.showsCursor = false
                    cfg.queueDepth = 3
                    let collector = SystemAudioCollector()
                    let stream = SCStream(filter: filter, configuration: cfg, delegate: nil)
                    try stream.addStreamOutput(collector, type: .audio, sampleHandlerQueue: DispatchQueue(label: "ai.backtext.sck.audio"))
                    try await stream.startCapture()
                    try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                    try await stream.stopCapture()
                    sysSamples = collector.snapshot()
                }
            } catch {
                // Non-fatal fallback
            }
            group.leave()
        }
    }

    group.wait()
    let micCount: Int = micSamples.count
    let sysCount: Int = sysSamples.count
    let micOk = (try? writeMono16kWav(samples: micSamples, to: micPath)) != nil && micCount > 0
    let sysOk = (try? writeMono16kWav(samples: sysSamples, to: sysPath)) != nil && sysCount > 0
    let payload: [String: Any] = [
        "mic_wav_path": jsonNullable(micOk ? micPath : nil),
        "mic_samples": micCount,
        "system_wav_path": jsonNullable(sysOk ? sysPath : nil),
        "system_samples": sysCount
    ]
    JSONOut.emit(payload)
}

func handleStreamDualAudio(outDir: String, chunkSecs: Double) {
    try? FileManager.default.createDirectory(atPath: outDir, withIntermediateDirectories: true)
    let effectiveChunkSecs = max(6.0, min(25.0, chunkSecs))

    let stopLock = NSLock()
    var shouldStop = false
    func requestStop() {
        stopLock.lock()
        shouldStop = true
        stopLock.unlock()
    }
    func isStopping() -> Bool {
        stopLock.lock()
        defer { stopLock.unlock() }
        return shouldStop
    }
    var flushRequested = false
    func requestFlush() {
        stopLock.lock()
        flushRequested = true
        stopLock.unlock()
    }
    func takeFlushRequest() -> Bool {
        stopLock.lock()
        defer { stopLock.unlock() }
        let requested = flushRequested
        flushRequested = false
        return requested
    }

    // Listen for stdin EOF, "stop" or "flush" from parent Rust process
    DispatchQueue.global(qos: .utility).async {
        while true {
            let data = FileHandle.standardInput.availableData
            if data.isEmpty {
                requestStop()
                break
            }
            let text = (String(data: data, encoding: .utf8) ?? "").lowercased()
            if text.contains("stop") {
                requestStop()
                break
            }
            if text.contains("flush") {
                requestFlush()
            }
        }
    }

    // Handle SIGTERM cleanly so final audio chunk is flushed
    signal(SIGTERM, SIG_IGN)
    let sigTermSrc = DispatchSource.makeSignalSource(signal: SIGTERM, queue: DispatchQueue.global())
    sigTermSrc.setEventHandler { requestStop() }
    sigTermSrc.resume()

    let micRec = ContinuousMicRecorder()
    micRec.start(bufferSize: 2048)

    var sysCollector: AnyObject? = nil
    var sysStream: AnyObject? = nil
    var sysActive = false
    var sysError: String? = nil

    if #available(macOS 13.0, *) {
        if CGPreflightScreenCaptureAccess() {
            let sem = DispatchSemaphore(value: 0)
            Task {
                do {
                    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
                    if let display = content.displays.first {
                        let filter = SCContentFilter(display: display, excludingApplications: [], exceptingWindows: [])
                        let cfg = SCStreamConfiguration()
                        cfg.capturesAudio = true
                        cfg.excludesCurrentProcessAudio = true
                        cfg.sampleRate = 48000
                        cfg.channelCount = 1
                        cfg.width = 2
                        cfg.height = 2
                        cfg.minimumFrameInterval = CMTime(value: 5, timescale: 1)
                        cfg.showsCursor = false
                        cfg.queueDepth = 3
                        let collector = SystemAudioCollector()
                        let stream = SCStream(filter: filter, configuration: cfg, delegate: nil)
                        try stream.addStreamOutput(collector, type: .audio, sampleHandlerQueue: DispatchQueue(label: "ai.backtext.sck.stream"))
                        try await stream.startCapture()
                        sysCollector = collector
                        sysStream = stream
                        sysActive = true
                    }
                } catch {
                    sysError = "System-Audio (ScreenCaptureKit): \(error.localizedDescription)"
                }
                sem.signal()
            }
            _ = sem.wait(timeout: .now() + 4)
        } else {
            sysError = "System-Audio benötigt Bildschirmaufnahme-Berechtigung."
        }
    }

    var callTap: AnyObject? = nil
    if #available(macOS 14.2, *) {
        callTap = CallAudioTap()
    }

    let startTime = Date()
    var lastFlush = Date()
    var chunkSeq: Int = 0

    func emitChunk(forceFinal: Bool, hadAudio: Bool) {
        let micSamples = micRec.drainSamples()
        var sysSamples: [Int16] = []
        if #available(macOS 13.0, *), let collector = sysCollector as? SystemAudioCollector {
            sysSamples = collector.drainSamples()
        }
        if #available(macOS 14.2, *), let tap = callTap as? CallAudioTap {
            let callSamples = tap.drainSamples()
            if !callSamples.isEmpty {
                sysSamples = mixAlignedAtEnd(sysSamples, callSamples)
            }
        }
        if !forceFinal && !hadAudio {
            return
        }
        let micCount: Int = micSamples.count
        let sysCount: Int = sysSamples.count
        if forceFinal && micCount < 8000 && sysCount < 8000 {
            return
        }
        if micCount == 0 && sysCount == 0 {
            return
        }
        chunkSeq += 1
        let micPath = (outDir as NSString).appendingPathComponent("chunk_\(chunkSeq)_mic.wav")
        let sysPath = (outDir as NSString).appendingPathComponent("chunk_\(chunkSeq)_system.wav")
        let micOk = micCount > 0 && (try? writeMono16kWav(samples: micSamples, to: micPath)) != nil
        let sysOk = sysCount > 0 && (try? writeMono16kWav(samples: sysSamples, to: sysPath)) != nil

        let payload: [String: Any] = [
            "type": "chunk",
            "seq": chunkSeq,
            "mic_wav_path": jsonNullable(micOk ? micPath : nil),
            "mic_samples": micCount,
            "system_wav_path": jsonNullable(sysOk ? sysPath : nil),
            "system_samples": sysCount
        ]
        JSONOut.emit(payload)
    }

    var speechMsSinceFlush: Double = 0.0
    var silenceAfterSpeechMs: Double = 0.0
    var hadAnyAudioSinceFlush: Bool = false
    var loopIter: Int = 0

    while !isStopping() {
        Thread.sleep(forTimeInterval: 0.2)
        loopIter += 1
        micRec.keepAlive()
        let elapsed = Int(Date().timeIntervalSince(startTime))
        let micRms = micRec.currentRms()
        var sysRms = 0.0
        if #available(macOS 13.0, *), let collector = sysCollector as? SystemAudioCollector {
            sysRms = collector.currentRms()
        }
        var callTapStatus = "off"
        var callTapProblem: String? = nil
        if #available(macOS 14.2, *), let tap = callTap as? CallAudioTap {
            if loopIter % 10 == 1 {
                tap.update()
            }
            sysRms = max(sysRms, tap.currentRms())
            callTapStatus = tap.status()
            callTapProblem = tap.problem()
        }

        let peakRms = max(micRms, sysRms)
        if peakRms >= 0.015 {
            hadAnyAudioSinceFlush = true
        }
        if peakRms >= 0.032 {
            speechMsSinceFlush += 200.0
            silenceAfterSpeechMs = 0.0
        } else if speechMsSinceFlush > 0.0 {
            silenceAfterSpeechMs += 200.0
        }

        if loopIter % 2 == 0 {
            let combinedErr: String? = micRec.errorMessage ?? sysError ?? callTapProblem
            let levelPayload: [String: Any] = [
                "type": "level",
                "mic_rms": micRms,
                "system_rms": sysRms,
                "mic_active": micRec.isRunning,
                "system_active": sysActive,
                "call_tap": callTapStatus,
                "elapsed_secs": elapsed,
                "error": jsonNullable(combinedErr)
            ]
            JSONOut.emit(levelPayload)
        }

        let sinceFlush = Date().timeIntervalSince(lastFlush)
        // Flush cleanly after a genuine sentence-end pause (>= 1.0s silence after >= 2.2s speech)
        let naturalPauseFlush = speechMsSinceFlush >= 2200.0 && silenceAfterSpeechMs >= 1000.0 && sinceFlush >= 4.0
        // At effectiveChunkSecs, allow up to +3.0s grace for a brief inter-word dip so words are never cut in half
        let softMaxFlush = sinceFlush >= effectiveChunkSecs && (silenceAfterSpeechMs >= 350.0 || peakRms < 0.028)
        let hardMaxFlush = sinceFlush >= (effectiveChunkSecs + 3.0)
        // Live answer help: hand over everything spoken so far without waiting for a pause
        let flushNow = takeFlushRequest()
        if naturalPauseFlush || softMaxFlush || hardMaxFlush || flushNow {
            let emitAudio = hadAnyAudioSinceFlush
            lastFlush = Date()
            speechMsSinceFlush = 0.0
            silenceAfterSpeechMs = 0.0
            hadAnyAudioSinceFlush = false
            emitChunk(forceFinal: false, hadAudio: emitAudio)
        }
        if flushNow {
            JSONOut.emit(["type": "flush_done"])
        }
    }

    // Final flush & clean shutdown
    micRec.stop()
    if #available(macOS 13.0, *), let stream = sysStream as? SCStream {
        let sem = DispatchSemaphore(value: 0)
        Task {
            try? await stream.stopCapture()
            sem.signal()
        }
        _ = sem.wait(timeout: .now() + 2)
    }
    if #available(macOS 14.2, *), let tap = callTap as? CallAudioTap {
        tap.stop()
    }
    emitChunk(forceFinal: true, hadAudio: true)
    sigTermSrc.cancel()
}

func matchMeetingFromStrings(bundleID: String, ownerName: String, title: String, url: String) -> (String, String)? {
    let bLow = bundleID.lowercased()
    let oLow = ownerName.lowercased()
    let tLow = title.lowercased()
    let uLow = url.lowercased()
    let combined = "\(bLow) \(oLow) \(tLow) \(uLow)"

    if bLow.contains("com.microsoft.teams") || oLow.contains("microsoft teams") {
        let cleanTitle = title.isEmpty ? "Microsoft Teams Meeting" : title
        return ("Microsoft Teams", cleanTitle)
    }
    if uLow.contains("teams.microsoft")
        || uLow.contains("teams.live")
        || uLow.contains("teams.cloud.microsoft")
        || tLow.contains("microsoft teams")
        || tLow.contains("teams.microsoft")
        || tLow.contains("teams.live")
    {
        let cleanTitle = title.isEmpty ? "Microsoft Teams (Browser)" : title
        return ("Microsoft Teams (Browser)", cleanTitle)
    }
    if bLow == "us.zoom.xos"
        || uLow.contains("zoom.us/j/")
        || uLow.contains("zoom.us/wc/")
        || tLow.contains("zoom meeting")
        || tLow.contains("zoom workplace")
    {
        let cleanTitle = title.isEmpty ? "Zoom Meeting" : title
        return ("Zoom", cleanTitle)
    }
    if uLow.contains("meet.google.com/")
        || tLow.contains("google meet")
        || tLow.hasPrefix("meet - ")
        || tLow.hasPrefix("meet – ")
    {
        let cleanTitle = title.isEmpty ? "Google Meet" : title
        return ("Google Meet", cleanTitle)
    }
    if (bLow.contains("slack") || oLow.contains("slack")) && tLow.contains("huddle") {
        let cleanTitle = title.isEmpty ? "Slack Huddle" : title
        return ("Slack Huddle", cleanTitle)
    }
    if bLow == "com.apple.facetime" || oLow == "facetime" {
        let cleanTitle = title.isEmpty ? "FaceTime" : title
        return ("FaceTime", cleanTitle)
    }
    if combined.contains("webex") {
        let cleanTitle = title.isEmpty ? "Cisco Webex" : title
        return ("Cisco Webex", cleanTitle)
    }
    if uLow.contains("whereby.com") || tLow.contains("whereby") {
        let cleanTitle = title.isEmpty ? "Whereby" : title
        return ("Whereby", cleanTitle)
    }
    if uLow.contains("meet.jit.si") || tLow.contains("jitsi meet") {
        let cleanTitle = title.isEmpty ? "Jitsi Meet" : title
        return ("Jitsi Meet", cleanTitle)
    }
    return nil
}

func activeMicBrowserBundles(_ procs: [ActiveMicProcess]) -> Set<String> {
    var bundles = Set<String>()
    for p in procs {
        let combined = "\(p.bundleID.lowercased()) \(p.command.lowercased())"
        if combined.contains("chrome") || combined.contains("chromium") {
            bundles.insert("com.google.Chrome")
            bundles.insert("org.chromium.Chromium")
        }
        if combined.contains("edge") || combined.contains("msedge") {
            bundles.insert("com.microsoft.edgemac")
        }
        if combined.contains("arc") || combined.contains("thebrowser") {
            bundles.insert("company.thebrowser.Browser")
            bundles.insert("company.thebrowser.dia")
        }
        if combined.contains("brave") {
            bundles.insert("com.brave.Browser")
        }
        if combined.contains("vivaldi") {
            bundles.insert("com.vivaldi.Vivaldi")
        }
        if combined.contains("safari") || combined.contains("webkit") {
            bundles.insert("com.apple.Safari")
        }
        if combined.contains("firefox") || combined.contains("plugin-container") {
            bundles.insert("org.mozilla.firefox")
        }
        if combined.contains("opera") {
            bundles.insert("com.operasoftware.Opera")
        }
    }
    return bundles
}

func activeMicMatchesWindowFamily(appLabel: String, bundleID: String, procs: [ActiveMicProcess]) -> Bool {
    let labelLow = appLabel.lowercased()
    let bidLow = bundleID.lowercased()
    let browserSet = activeMicBrowserBundles(procs)

    if labelLow.contains("browser") || isBrowserBundleID(bidLow) {
        if !browserSet.isEmpty {
            return true
        }
    }
    for p in procs {
        let combined = "\(p.bundleID.lowercased()) \(p.command.lowercased())"
        if labelLow.contains("teams") && (combined.contains("teams") || combined.contains("msteams")) {
            return true
        }
        if labelLow.contains("zoom") && (combined.contains("zoom") || combined.contains("cpthost")) {
            return true
        }
        if labelLow.contains("webex") && combined.contains("webex") {
            return true
        }
        if labelLow.contains("slack") && combined.contains("slack") {
            return true
        }
        if labelLow.contains("facetime") && (combined.contains("facetime") || combined.contains("avconferenced")) {
            return true
        }
        if (labelLow.contains("meet") || labelLow.contains("whereby") || labelLow.contains("jitsi"))
            && !browserSet.isEmpty
        {
            return true
        }
    }
    return false
}

func scanBrowserMeetingTab(runningApps: [NSRunningApplication], allowedBundles: Set<String>? = nil) -> (String, String)? {
    let chromiumBundles: [(String, String)] = [
        ("com.google.Chrome", "Google Chrome"),
        ("company.thebrowser.Browser", "Arc"),
        ("com.microsoft.edgemac", "Microsoft Edge"),
        ("com.brave.Browser", "Brave Browser"),
        ("com.vivaldi.Vivaldi", "Vivaldi"),
        ("org.chromium.Chromium", "Chromium"),
        ("com.operasoftware.Opera", "Opera")
    ]
    let runningBundles = Set(runningApps.compactMap { $0.bundleIdentifier })

    for (bid, appName) in chromiumBundles {
        if !runningBundles.contains(bid) { continue }
        if let allowed = allowedBundles, !allowed.contains(bid) { continue }
        let script = """
        tell application "\(appName)"
            repeat with w in windows
                repeat with t in tabs of w
                    set u to URL of t
                    if u contains "teams.microsoft" or u contains "teams.live" or u contains "teams.cloud.microsoft" or u contains "meet.google.com/" or u contains "zoom.us/j/" or u contains "zoom.us/wc/" or u contains "whereby.com" or u contains "meet.jit.si" then
                        return (title of t) & "|||" & u
                    end if
                end repeat
            end repeat
        end tell
        """
        let res = runOsaWithTimeout(script, timeoutMs: 1200)
        if !res.isEmpty {
            let parts = res.components(separatedBy: "|||")
            let tabTitle = parts.first ?? ""
            let tabUrl = parts.count > 1 ? parts[1] : ""
            if let matched = matchMeetingFromStrings(bundleID: bid, ownerName: appName, title: tabTitle, url: tabUrl) {
                return matched
            }
        }
    }

    if runningBundles.contains("com.apple.Safari")
        && (allowedBundles == nil || allowedBundles!.contains("com.apple.Safari"))
    {
        let script = """
        tell application "Safari"
            repeat with w in windows
                repeat with t in tabs of w
                    set u to URL of t
                    if u contains "teams.microsoft" or u contains "teams.live" or u contains "teams.cloud.microsoft" or u contains "meet.google.com/" or u contains "zoom.us/j/" or u contains "zoom.us/wc/" or u contains "whereby.com" or u contains "meet.jit.si" then
                        return (name of t) & "|||" & u
                    end if
                end repeat
            end repeat
        end tell
        """
        let res = runOsaWithTimeout(script, timeoutMs: 1200)
        if !res.isEmpty {
            let parts = res.components(separatedBy: "|||")
            let tabTitle = parts.first ?? ""
            let tabUrl = parts.count > 1 ? parts[1] : ""
            if let matched = matchMeetingFromStrings(bundleID: "com.apple.Safari", ownerName: "Safari", title: tabTitle, url: tabUrl) {
                return matched
            }
        }
    }

    return nil
}

func matchActiveMicProcess(_ proc: ActiveMicProcess) -> (String, String)? {
    let bLow = proc.bundleID.lowercased()
    let cLow = proc.command.lowercased()
    let combined = "\(bLow) \(cLow)"
    if combined.contains("teams") || combined.contains("msteams") {
        return ("Microsoft Teams", "Microsoft Teams Meeting")
    }
    if combined.contains("zoom.us") || bLow == "us.zoom.xos" || cLow.contains("cpthost") {
        return ("Zoom", "Zoom Meeting")
    }
    if combined.contains("facetime") || combined.contains("avconferenced") {
        return ("FaceTime", "FaceTime")
    }
    if combined.contains("webex") {
        return ("Cisco Webex", "Cisco Webex")
    }
    if combined.contains("slack") {
        return ("Slack Huddle", "Slack Huddle")
    }
    if combined.contains("discord") {
        return ("Discord", "Discord Call")
    }
    return nil
}

func handleAudioEnvironment() {
    let runningApps = NSWorkspace.shared.runningApplications
    var pidMap: [Int32: (String, String)] = [:]
    for app in runningApps {
        pidMap[app.processIdentifier] = (app.bundleIdentifier ?? "", app.localizedName ?? "")
    }

    // Prefer macOS 14.2+ per-process CoreAudio mic check that ignores backtext's own recorder PID!
    let externalMics = activeExternalMicProcesses(pidMap: pidMap)
    let perProcessAvailable = externalMics != nil
    let externalMicRunning: Bool = externalMics.map { !$0.isEmpty } ?? isAnyInputDeviceRunning()

    var detectedApp: String? = nil
    var detectedTitle: String? = nil
    var hasCallControls: Bool = false

    // When macOS 14.2+ per-process API confirms NO external app holds the mic, any open
    // Teams/Zoom/Meet window is just an idle lobby/chat window — do NOT report an active call
    // so MeetingDetector cleanly enters GraceCooldown and ends the meeting!
    if externalMicRunning || !perProcessAvailable {
        let activeProcs = externalMics ?? []
        let activeBrowsers = activeMicBrowserBundles(activeProcs)
        let teamsMicActive = activeProcs.contains {
            let c = "\($0.bundleID.lowercased()) \($0.command.lowercased())"
            return c.contains("teams") || c.contains("msteams")
        }

        // 1. Scan ALL on-screen windows (not just frontmost!) — catches Teams Desktop, Teams Browser/PWA, Zoom, Meet, Slack Huddle
        if let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] {
            var teamsWindowCount: Int = 0
            for win in list {
                let layer = (win[kCGWindowLayer as String] as? Int) ?? 0
                if layer != 0 { continue }
                let ownerPid = (win[kCGWindowOwnerPID as String] as? Int32) ?? 0
                let info = pidMap[ownerPid]
                let bid = info?.0 ?? ""
                let ownerName = (win[kCGWindowOwnerName as String] as? String) ?? (info?.1 ?? "")
                let winTitle = (win[kCGWindowName as String] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let bounds = win[kCGWindowBounds as String] as? [String: Any]
                let width = (bounds?["Width"] as? Double) ?? 0.0
                let height = (bounds?["Height"] as? Double) ?? 0.0
                if width < 120.0 || height < 80.0 { continue }

                let bLow = bid.lowercased()
                if bLow.contains("com.microsoft.teams") || ownerName.lowercased().contains("microsoft teams") {
                    teamsWindowCount += 1
                }

                if let (appLabel, mtgTitle) = matchMeetingFromStrings(bundleID: bid, ownerName: ownerName, title: winTitle, url: "") {
                    // When per-process mic tracking is available, verify the matching app/browser
                    // family is actually one of the processes holding the microphone!
                    if perProcessAvailable && !activeMicMatchesWindowFamily(appLabel: appLabel, bundleID: bid, procs: activeProcs) {
                        continue
                    }
                    let tLow = winTitle.lowercased()
                    let isDedicatedCallTitle = tLow.contains("besprechung")
                        || tLow.contains("meeting")
                        || tLow.contains("anruf")
                        || tLow.contains("call")
                        || tLow.contains("huddle")
                        || tLow.contains("meet.google")
                        || tLow.contains("meet - ")
                        || tLow.contains("meet – ")
                        || (appLabel.contains("Teams") && !winTitle.isEmpty && tLow != "microsoft teams" && tLow != "teams" && !tLow.hasPrefix("chat |") && !tLow.hasPrefix("kalender |") && !tLow.hasPrefix("calendar |") && !tLow.hasPrefix("aktivität |") && !tLow.hasPrefix("activity |"))
                    if (externalMicRunning && isDedicatedCallTitle) || (!perProcessAvailable && isDedicatedCallTitle) {
                        detectedApp = appLabel
                        detectedTitle = mtgTitle
                        hasCallControls = true
                        break
                    }
                }
            }
            // Teams desktop opens a 2nd dedicated meeting window alongside main chat window during active calls
            if detectedApp == nil && teamsWindowCount >= 2 && externalMicRunning && (!perProcessAvailable || teamsMicActive) {
                detectedApp = "Microsoft Teams"
                detectedTitle = "Microsoft Teams Meeting"
                hasCallControls = true
            }
        }

        // 2. If a browser is actively holding the mic and no visible window title matched,
        //    scan ONLY the open tabs of browser(s) currently using the mic!
        if detectedApp == nil && externalMicRunning && (!perProcessAvailable || !activeBrowsers.isEmpty) {
            let allowed = perProcessAvailable ? activeBrowsers : nil
            if let (appLabel, mtgTitle) = scanBrowserMeetingTab(runningApps: runningApps, allowedBundles: allowed) {
                detectedApp = appLabel
                detectedTitle = mtgTitle
                hasCallControls = true
            }
        }

        // 3. Match directly against the exact external process(es) holding the microphone
        //    (never blindly checks idle background Teams/Zoom apps!)
        if detectedApp == nil, let micProcs = externalMics {
            for proc in micProcs {
                if let (appLabel, mtgTitle) = matchActiveMicProcess(proc) {
                    detectedApp = appLabel
                    detectedTitle = mtgTitle
                    hasCallControls = true
                    break
                }
            }
        }
    }

    let payload: [String: Any] = [
        "microphone_in_use": externalMicRunning,
        "per_process_mic_checked": perProcessAvailable,
        "system_audio_active": externalMicRunning && (detectedApp != nil),
        "has_call_controls_ui": hasCallControls,
        "detected_meeting_app": jsonNullable(detectedApp),
        "detected_meeting_title": jsonNullable(detectedTitle)
    ]
    JSONOut.emit(payload)
}

func handleRecordDictation(outPath: String) {
    let cond = NSCondition()
    var shouldStop = false
    func requestStop() {
        cond.lock()
        shouldStop = true
        cond.signal()
        cond.unlock()
    }
    func isStopping() -> Bool {
        cond.lock()
        defer { cond.unlock() }
        return shouldStop
    }

    DispatchQueue.global(qos: .userInteractive).async {
        while true {
            let data = FileHandle.standardInput.availableData
            if data.isEmpty {
                requestStop()
                break
            }
            if let text = String(data: data, encoding: .utf8), text.lowercased().contains("stop") {
                requestStop()
                break
            }
        }
    }

    signal(SIGTERM, SIG_IGN)
    let sigTermSrc = DispatchSource.makeSignalSource(signal: SIGTERM, queue: DispatchQueue.global())
    sigTermSrc.setEventHandler { requestStop() }
    sigTermSrc.resume()

    let frontApp = NSWorkspace.shared.frontmostApplication
    let targetApp = frontApp?.localizedName
    let targetPid = frontApp.map { Int($0.processIdentifier) }
    let micRec = ContinuousMicRecorder()
    micRec.start()
    let startedPayload: [String: Any] = [
        "type": "started",
        "mic_active": micRec.isRunning,
        "target_app": jsonNullable(targetApp),
        "target_pid": jsonNullable(targetPid),
        "error": jsonNullable(micRec.errorMessage)
    ]
    JSONOut.emit(startedPayload)

    let startTime = Date()
    var lastLevelTime = Date.distantPast
    var peakSinceLevel: Double = 0.0
    var lastPreviewTime = Date()
    var lastPreviewSampleCount: Int = 0
    var hadSpeechSincePreview = false
    var previewSeq: Int = 0
    var createdPreviewPaths: [String] = []

    // Max safety limit: 5 minutes continuous dictation
    while !isStopping() && Date().timeIntervalSince(startTime) < 300.0 {
        cond.lock()
        if !shouldStop {
            cond.wait(until: Date().addingTimeInterval(0.03))
        }
        let stoppedNow = shouldStop
        cond.unlock()
        if stoppedNow { break }

        let now = Date()
        let elapsedMs: Int = Int(now.timeIntervalSince(startTime) * 1000.0)
        micRec.keepAlive()
        let rms: Double = micRec.currentRms()
        let peakRms: Double = micRec.takePeakRms()
        let instantLevel = max(rms, peakRms)
        if instantLevel > peakSinceLevel {
            peakSinceLevel = instantLevel
        }
        if peakRms >= 0.010 || rms >= 0.010 {
            hadSpeechSincePreview = true
        }
        if now.timeIntervalSince(lastLevelTime) >= 0.06 {
            let emittedLevel = min(1.0, max(rms, peakSinceLevel))
            let lvl: [String: Any] = [
                "type": "level",
                "rms": emittedLevel,
                "elapsed_ms": elapsedMs,
                "mic_active": micRec.isRunning,
                "error": jsonNullable(micRec.errorMessage)
            ]
            JSONOut.emit(lvl)
            peakSinceLevel = 0.0
            lastLevelTime = now
        }

        // Emit rolling live-preview WAV every ~1.0s when new speech arrived
        let currentCount = micRec.sampleCount()
        if hadSpeechSincePreview
            && currentCount >= 8_000
            && (currentCount - lastPreviewSampleCount) >= 6_400
            && now.timeIntervalSince(lastPreviewTime) >= 1.0
        {
            let snap = micRec.snapshotSamples(maxTailSamples: 320_000)
            previewSeq += 1
            let seqPath = "\(outPath).preview.\(previewSeq).wav"
            if (try? writeMono16kWav(samples: snap, to: seqPath)) != nil {
                createdPreviewPaths.append(seqPath)
                if createdPreviewPaths.count > 3 {
                    let oldPath = createdPreviewPaths.removeFirst()
                    try? FileManager.default.removeItem(atPath: oldPath)
                }
                let previewPayload: [String: Any] = [
                    "type": "preview",
                    "wav_path": seqPath,
                    "elapsed_ms": elapsedMs
                ]
                JSONOut.emit(previewPayload)
                lastPreviewTime = now
                lastPreviewSampleCount = currentCount
                hadSpeechSincePreview = false
            }
        }
    }

    micRec.stop()
    sigTermSrc.cancel()
    for p in createdPreviewPaths {
        try? FileManager.default.removeItem(atPath: p)
    }
    let samples = micRec.drainSamples()
    let sampleCount: Int = samples.count
    let durMs: Int = Int(Date().timeIntervalSince(startTime) * 1000.0)
    let ok = sampleCount > 1600 && (try? writeMono16kWav(samples: samples, to: outPath)) != nil
    let donePayload: [String: Any] = [
        "type": "done",
        "ok": ok,
        "wav_path": jsonNullable(ok ? outPath : nil),
        "samples": sampleCount,
        "duration_ms": durMs,
        "error": jsonNullable(micRec.errorMessage)
    ]
    JSONOut.emit(donePayload)
}

/// Persistent pre-warmed dictation worker (`dictation-daemon`) that eliminates per-dictation
/// process spawn, Swift/AVFoundation dyld loading, and cold CoreAudio HAL graph setup while
/// keeping the microphone completely OFF (no orange indicator) whenever idle.
func handleDictationDaemon() {
    let micRec = ContinuousMicRecorder()
    micRec.prepare()

    let cond = NSCondition()
    var pendingStartPath: String? = nil
    var activeStopRequested = false
    var activeCancelRequested = false
    var shouldQuit = false

    signal(SIGTERM, SIG_IGN)
    let sigTermSrc = DispatchSource.makeSignalSource(signal: SIGTERM, queue: DispatchQueue.global())
    sigTermSrc.setEventHandler {
        cond.lock()
        shouldQuit = true
        activeCancelRequested = true
        cond.broadcast()
        cond.unlock()
    }
    sigTermSrc.resume()

    DispatchQueue.global(qos: .userInteractive).async {
        while let line = readLine(strippingNewline: true) {
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty { continue }
            var cmd = ""
            var wavPath: String? = nil
            if let data = trimmed.data(using: .utf8),
               let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                cmd = (obj["cmd"] as? String ?? "").lowercased()
                wavPath = obj["wav_path"] as? String
            } else {
                cmd = trimmed.lowercased()
            }

            cond.lock()
            switch cmd {
            case "start":
                pendingStartPath = wavPath ?? secureTempFilePath("backtext-dictation.wav")
                activeStopRequested = false
                activeCancelRequested = false
                cond.broadcast()
            case "stop":
                activeStopRequested = true
                cond.broadcast()
            case "cancel":
                activeCancelRequested = true
                cond.broadcast()
            case "quit", "exit":
                shouldQuit = true
                activeCancelRequested = true
                cond.broadcast()
            default:
                break
            }
            cond.unlock()
            if cmd == "quit" || cmd == "exit" {
                break
            }
        }
        cond.lock()
        shouldQuit = true
        activeCancelRequested = true
        cond.broadcast()
        cond.unlock()
    }

    let readyPayload: [String: Any] = ["type": "daemon_ready"]
    JSONOut.emit(readyPayload)

    while true {
        cond.lock()
        while pendingStartPath == nil && !shouldQuit {
            cond.wait()
        }
        if shouldQuit {
            cond.unlock()
            break
        }
        let outPath = pendingStartPath!
        pendingStartPath = nil
        activeStopRequested = false
        activeCancelRequested = false
        cond.unlock()

        let frontApp = freshFrontmostApplication()
        let targetApp = frontApp?.localizedName
        let targetPid = frontApp.map { Int($0.processIdentifier) }
        micRec.start()
        let startedPayload: [String: Any] = [
            "type": "started",
            "mic_active": micRec.isRunning,
            "target_app": jsonNullable(targetApp),
            "target_pid": jsonNullable(targetPid),
            "error": jsonNullable(micRec.errorMessage)
        ]
        JSONOut.emit(startedPayload)

        let startTime = Date()
        var lastLevelTime = Date.distantPast
        var peakSinceLevel: Double = 0.0
        var lastPreviewTime = Date()
        var lastPreviewSampleCount: Int = 0
        var hadSpeechSincePreview = false
        var previewSeq: Int = 0
        var createdPreviewPaths: [String] = []
        var wasCancelled = false

        while Date().timeIntervalSince(startTime) < 300.0 {
            cond.lock()
            if !activeStopRequested && !activeCancelRequested && !shouldQuit {
                cond.wait(until: Date().addingTimeInterval(0.03))
            }
            let stopNow = activeStopRequested || activeCancelRequested || shouldQuit
            wasCancelled = activeCancelRequested || shouldQuit
            cond.unlock()
            if stopNow { break }

            let now = Date()
            let elapsedMs: Int = Int(now.timeIntervalSince(startTime) * 1000.0)
            micRec.keepAlive()
            let rms: Double = micRec.currentRms()
            let peakRms: Double = micRec.takePeakRms()
            let instantLevel = max(rms, peakRms)
            if instantLevel > peakSinceLevel {
                peakSinceLevel = instantLevel
            }
            if peakRms >= 0.010 || rms >= 0.010 {
                hadSpeechSincePreview = true
            }
            if now.timeIntervalSince(lastLevelTime) >= 0.06 {
                let emittedLevel = min(1.0, max(rms, peakSinceLevel))
                let levelPayload: [String: Any] = [
                    "type": "level",
                    "rms": emittedLevel,
                    "elapsed_ms": elapsedMs,
                    "mic_active": micRec.isRunning,
                    "error": jsonNullable(micRec.errorMessage)
                ]
                JSONOut.emit(levelPayload)
                peakSinceLevel = 0.0
                lastLevelTime = now
            }

            let currentCount = micRec.sampleCount()
            if hadSpeechSincePreview
                && currentCount >= 8_000
                && (currentCount - lastPreviewSampleCount) >= 6_400
                && now.timeIntervalSince(lastPreviewTime) >= 1.0
            {
                let snap = micRec.snapshotSamples(maxTailSamples: 320_000)
                previewSeq += 1
                let seqPath = "\(outPath).preview.\(previewSeq).wav"
                if (try? writeMono16kWav(samples: snap, to: seqPath)) != nil {
                    createdPreviewPaths.append(seqPath)
                    if createdPreviewPaths.count > 3 {
                        let oldPath = createdPreviewPaths.removeFirst()
                        try? FileManager.default.removeItem(atPath: oldPath)
                    }
                    let previewPayload: [String: Any] = [
                        "type": "preview",
                        "wav_path": seqPath,
                        "elapsed_ms": elapsedMs
                    ]
                    JSONOut.emit(previewPayload)
                    lastPreviewTime = now
                    lastPreviewSampleCount = currentCount
                    hadSpeechSincePreview = false
                }
            }
        }

        micRec.stop()
        for p in createdPreviewPaths {
            try? FileManager.default.removeItem(atPath: p)
        }
        let samples = micRec.drainSamples()
        let sampleCount: Int = samples.count
        let durMs: Int = Int(Date().timeIntervalSince(startTime) * 1000.0)
        // Silent although keepAlive() reopened the microphone: say so, and let the app start a fresh
        // process for the next dictation instead of staying silent until the app is restarted.
        let wentSilent = durMs >= 700 && !micRec.hasHeardSignal()
        let ok = !wasCancelled && !wentSilent && sampleCount > 1600 && (try? writeMono16kWav(samples: samples, to: outPath)) != nil
        let donePayload: [String: Any] = [
            "type": "done",
            "ok": ok,
            "wav_path": jsonNullable(ok ? outPath : nil),
            "samples": sampleCount,
            "duration_ms": durMs,
            "error": jsonNullable(micRec.errorMessage ?? (wentSilent ? "Mikrofon-Aufnahme ohne Ton. Bitte noch einmal diktieren." : nil))
        ]
        JSONOut.emit(donePayload)
        if wentSilent { break }

        // Re-prepare CoreAudio graph for the next dictation while keeping the mic hardware OFF
        micRec.prepare()
    }

    micRec.stop()
    sigTermSrc.cancel()
}

/// Captures every NSPasteboardItem and every concrete (type, Data) representation so
/// images, screenshots, files, RTF, HTML, and custom app clipboard data survive intact.
func snapshotPasteboardItems(_ pb: NSPasteboard) -> [[(NSPasteboard.PasteboardType, Data)]] {
    var snapshot: [[(NSPasteboard.PasteboardType, Data)]] = []
    guard let items = pb.pasteboardItems else { return snapshot }
    for item in items {
        var entries: [(NSPasteboard.PasteboardType, Data)] = []
        for ptype in item.types {
            if let data = item.data(forType: ptype) {
                entries.append((ptype, data))
            }
        }
        if !entries.isEmpty {
            snapshot.append(entries)
        }
    }
    return snapshot
}

/// Writes temporary Voice Typing text tagged with standard nspasteboard.org transient markers
/// so clipboard history managers (Raycast, Maccy, Alfred, Paste, backtext) ignore it completely.
@discardableResult
func writeTransientPasteboardText(_ pb: NSPasteboard, text: String) -> Int {
    let item = NSPasteboardItem()
    item.setString(text, forType: .string)
    let marker = Data()
    item.setData(marker, forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
    item.setData(marker, forType: NSPasteboard.PasteboardType("org.nspasteboard.AutoGeneratedType"))
    item.setData(marker, forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
    item.setData(marker, forType: NSPasteboard.PasteboardType("ai.backtext.VoiceTypingTransient"))
    pb.clearContents()
    pb.writeObjects([item])
    return pb.changeCount
}

func restorePasteboardItems(_ pb: NSPasteboard, saved: [[(NSPasteboard.PasteboardType, Data)]]) {
    pb.clearContents()
    if saved.isEmpty {
        return
    }
    var restored: [NSPasteboardItem] = []
    for entries in saved {
        let item = NSPasteboardItem()
        for (ptype, data) in entries {
            item.setData(data, forType: ptype)
        }
        restored.append(item)
    }
    pb.writeObjects(restored)
}

/// Interactive clipboard guard (`clipboard-guard`) used by in-process Cmd+V pasting:
/// snapshots ALL clipboard items/types in RAM, writes transient Voice Typing text, emits `{"ready":true}`,
/// and restores the exact original clipboard on `"restore"` or stdin EOF (provided user didn't copy something new).
func handleClipboardGuard() {
    guard let firstLine = readLine(strippingNewline: true) else {
        let failPayload: [String: Any] = ["ready": false]
        JSONOut.emit(failPayload)
        return
    }
    var text = firstLine
    if let data = firstLine.data(using: .utf8),
       let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
       let parsed = obj["text"] as? String {
        text = parsed
    }
    if text.isEmpty {
        let failPayload: [String: Any] = ["ready": false]
        JSONOut.emit(failPayload)
        return
    }

    let pb = NSPasteboard.general
    let saved = snapshotPasteboardItems(pb)
    let ourChangeCount = writeTransientPasteboardText(pb, text: text)
    let readyPayload: [String: Any] = ["ready": true, "change_count": ourChangeCount]
    JSONOut.emit(readyPayload)

    // Wait for parent `"restore\n"` command or stdin EOF (guarantees restore even on error/drop!)
    _ = readLine(strippingNewline: true)

    var restored = false
    if pb.changeCount == ourChangeCount {
        restorePasteboardItems(pb, saved: saved)
        restored = true
    }
    let donePayload: [String: Any] = ["restored": restored]
    JSONOut.emit(donePayload)
}

func handlePasteText() {
    let inputData = FileHandle.standardInput.readDataToEndOfFile()
    let text = String(data: inputData, encoding: .utf8) ?? ""
    if text.isEmpty {
        let res: [String: Any] = ["ok": false]
        JSONOut.emit(res)
        return
    }
    let pb = NSPasteboard.general
    let saved = snapshotPasteboardItems(pb)
    let ourChangeCount = writeTransientPasteboardText(pb, text: text)
    Thread.sleep(forTimeInterval: 0.04)

    var posted = false
    if let src = CGEventSource(stateID: .hidSystemState),
       let keyDown = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: true),
       let keyUp = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: false) {
        keyDown.flags = .maskCommand
        keyUp.flags = .maskCommand
        keyDown.post(tap: .cghidEventTap)
        keyUp.post(tap: .cghidEventTap)
        posted = true
    }

    // Brief delay so target app reads pasted string before restoring user's original clipboard
    Thread.sleep(forTimeInterval: 0.28)
    if pb.changeCount == ourChangeCount {
        restorePasteboardItems(pb, saved: saved)
    }

    let res: [String: Any] = ["ok": posted]
    JSONOut.emit(res)
}

func handleRecordMic(outPath: String, seconds: Double) {
    let samples = recordMicrophoneSamples(durationSecs: seconds)
    let sampleCount: Int = samples.count
    let ok = (try? writeMono16kWav(samples: samples, to: outPath)) != nil && sampleCount > 0
    let payload: [String: Any] = ["ok": ok, "wav_path": outPath, "samples": sampleCount]
    JSONOut.emit(payload)
}

/// `convert-media`: writes the audio of an audio/video file as 16 kHz mono PCM16 WAV.
/// Streams buffer by buffer; the parent process limits the total time and can kill us.
func handleConvertMedia(inPath: String, outPath: String) {
    let maxSecs: Double = 4 * 60 * 60
    let maxBytes: Int = 4 * 60 * 60 * 16000 * 2
    let unreadable = "Die Datei konnte nicht gelesen werden."
    let tooLong = "Die Datei ist länger als 4 Stunden."

    func fail(_ message: String, detail: Error? = nil) {
        if let detail = detail {
            FileHandle.standardError.write(Data("\(detail)\n".utf8))
        }
        let payload: [String: Any] = ["ok": false, "error": message]
        JSONOut.emit(payload)
    }

    guard !inPath.isEmpty, !outPath.isEmpty, FileManager.default.isReadableFile(atPath: inPath) else {
        fail(unreadable)
        return
    }
    let asset = AVURLAsset(url: URL(fileURLWithPath: inPath))
    guard asset.isReadable else {
        fail(unreadable)
        return
    }
    let allTracks: [AVAssetTrack] = asset.tracks(withMediaType: .audio)
    // Alternative languages are disabled tracks; enabled ones (e.g. mic + system audio) belong together.
    let enabledTracks = allTracks.filter { $0.isEnabled }
    let tracks = enabledTracks.isEmpty ? Array(allTracks.prefix(1)) : enabledTracks
    guard !tracks.isEmpty else {
        fail("Die Datei hat keine Tonspur.")
        return
    }
    let estimatedSecs = CMTimeGetSeconds(asset.duration)
    if estimatedSecs.isFinite && estimatedSecs > maxSecs {
        fail(tooLong)
        return
    }

    let reader: AVAssetReader
    do {
        reader = try AVAssetReader(asset: asset)
    } catch {
        fail(unreadable, detail: error)
        return
    }
    let settings: [String: Any] = [
        AVFormatIDKey: Int(kAudioFormatLinearPCM),
        AVSampleRateKey: 16000.0,
        AVNumberOfChannelsKey: 1,
        AVLinearPCMBitDepthKey: 16,
        AVLinearPCMIsFloatKey: false,
        AVLinearPCMIsBigEndianKey: false,
        AVLinearPCMIsNonInterleaved: false
    ]
    let output = AVAssetReaderAudioMixOutput(audioTracks: tracks, audioSettings: settings)
    output.alwaysCopiesSampleData = false
    guard reader.canAdd(output) else {
        fail(unreadable)
        return
    }
    reader.add(output)

    let writeFailed = "Die Tonspur konnte nicht gespeichert werden."
    // Zeros keep the place of the header, which needs the final size.
    let headerSize = mono16kWavHeader(dataSize: 0).count
    guard FileManager.default.createFile(
        atPath: outPath,
        contents: Data(count: headerSize),
        attributes: [.posixPermissions: NSNumber(value: 0o600)]
    ), let file = FileHandle(forWritingAtPath: outPath) else {
        fail(writeFailed)
        return
    }
    defer { try? file.close() }

    guard reader.startReading() else {
        fail(unreadable, detail: reader.error)
        return
    }
    var dataBytes: Int = 0
    do {
        try file.seek(toOffset: UInt64(headerSize))
        var hasMore = true
        while hasMore && dataBytes <= maxBytes {
            hasMore = try autoreleasepool { () throws -> Bool in
                guard let sample = output.copyNextSampleBuffer() else { return false }
                guard let block = CMSampleBufferGetDataBuffer(sample) else { return true }
                let length: Int = CMBlockBufferGetDataLength(block)
                guard length > 0 else { return true }
                var pcm = Data(count: length)
                let status: OSStatus = pcm.withUnsafeMutableBytes { (raw: UnsafeMutableRawBufferPointer) -> OSStatus in
                    guard let base = raw.baseAddress else { return -1 }
                    return CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: base)
                }
                guard status == noErr else {
                    throw NSError(domain: NSOSStatusErrorDomain, code: Int(status), userInfo: nil)
                }
                try file.write(contentsOf: pcm)
                dataBytes += length
                return true
            }
        }
        if dataBytes > maxBytes {
            reader.cancelReading()
            fail(tooLong)
            return
        }
        // The loop also ends when reading breaks off in the middle of the file.
        guard reader.status == .completed else {
            fail(unreadable, detail: reader.error)
            return
        }
        try file.seek(toOffset: 0)
        try file.write(contentsOf: mono16kWavHeader(dataSize: UInt32(dataBytes)))
    } catch {
        reader.cancelReading()
        fail(writeFailed, detail: error)
        return
    }
    let payload: [String: Any] = ["ok": true, "duration_ms": dataBytes * 1000 / (16000 * 2)]
    JSONOut.emit(payload)
}

// ============================================================================
// Native macOS Power-Shortcut Watcher (`watch-hotkey`)
// Supports side-specific modifiers (Left/Right Option, Command, Control, Shift),
// Fn, multi-modifier chords (`Modifier:Fn+Option`, `Modifier:Fn+RightOption`),
// double-taps (`DoubleTap:Fn`, `DoubleTap:RightOption`), and extended key combos
// (`Fn+Space`, `RightOption+D`, `F13`–`F20`) with zero false triggers during
// normal typing chords (e.g. Option+L -> '@').
// ============================================================================

struct PhysMod: OptionSet {
    let rawValue: UInt16

    static let fn           = PhysMod(rawValue: 1 << 0)
    static let leftControl  = PhysMod(rawValue: 1 << 1)
    static let rightControl = PhysMod(rawValue: 1 << 2)
    static let leftOption   = PhysMod(rawValue: 1 << 3)
    static let rightOption  = PhysMod(rawValue: 1 << 4)
    static let leftShift    = PhysMod(rawValue: 1 << 5)
    static let rightShift   = PhysMod(rawValue: 1 << 6)
    static let leftCommand  = PhysMod(rawValue: 1 << 7)
    static let rightCommand = PhysMod(rawValue: 1 << 8)

    static let anyControl: PhysMod = [.leftControl, .rightControl]
    static let anyOption: PhysMod  = [.leftOption, .rightOption]
    static let anyShift: PhysMod   = [.leftShift, .rightShift]
    static let anyCommand: PhysMod = [.leftCommand, .rightCommand]
}

struct ModRequirement {
    let accepted: PhysMod

    func isSatisfied(by active: PhysMod) -> Bool {
        return !active.intersection(accepted).isEmpty
    }

    static func parse(_ token: String) -> ModRequirement? {
        switch token.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "Fn":
            return ModRequirement(accepted: .fn)
        case "Option", "Alt":
            return ModRequirement(accepted: .anyOption)
        case "LeftOption":
            return ModRequirement(accepted: .leftOption)
        case "RightOption":
            return ModRequirement(accepted: .rightOption)
        case "Command", "Super", "Cmd", "CommandOrControl":
            return ModRequirement(accepted: .anyCommand)
        case "LeftCommand":
            return ModRequirement(accepted: .leftCommand)
        case "RightCommand":
            return ModRequirement(accepted: .rightCommand)
        case "Control", "Ctrl":
            return ModRequirement(accepted: .anyControl)
        case "LeftControl":
            return ModRequirement(accepted: .leftControl)
        case "RightControl":
            return ModRequirement(accepted: .rightControl)
        case "Shift":
            return ModRequirement(accepted: .anyShift)
        case "LeftShift":
            return ModRequirement(accepted: .leftShift)
        case "RightShift":
            return ModRequirement(accepted: .rightShift)
        default:
            return nil
        }
    }
}

private let kDeviceLControlMask: UInt64 = 0x0000_0001
private let kDeviceLShiftMask: UInt64   = 0x0000_0002
private let kDeviceRShiftMask: UInt64   = 0x0000_0004
private let kDeviceLCommandMask: UInt64 = 0x0000_0008
private let kDeviceRCommandMask: UInt64 = 0x0000_0010
private let kDeviceLOptionMask: UInt64  = 0x0000_0020
private let kDeviceROptionMask: UInt64  = 0x0000_0040
private let kDeviceRControlMask: UInt64 = 0x0000_2000

private let kVKEscape: CGKeyCode       = 53
private let kVKRightCommand: CGKeyCode = 54
private let kVKLeftCommand: CGKeyCode  = 55
private let kVKLeftShift: CGKeyCode    = 56
private let kVKLeftOption: CGKeyCode   = 58
private let kVKLeftControl: CGKeyCode  = 59
private let kVKRightShift: CGKeyCode   = 60
private let kVKRightOption: CGKeyCode  = 61
private let kVKRightControl: CGKeyCode = 62
private let kVKFunction: CGKeyCode     = 63

/// Keys where macOS HID sets `CGEventFlags.maskSecondaryFn` even when physical Fn is NOT pressed.
private let kSpuriousFnKeyCodes: Set<CGKeyCode> = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, // F1..F12
    105, 107, 113, 106, 64, 79, 80, 90,                     // F13..F20
    115, 116, 117, 119, 121, 123, 124, 125, 126             // Home, PageUp, Delete, End, PageDown, Arrows
]

func keyTokenToCGKeyCode(_ token: String) -> CGKeyCode? {
    switch token.trimmingCharacters(in: .whitespacesAndNewlines) {
    case "A": return 0
    case "S": return 1
    case "D": return 2
    case "F": return 3
    case "H": return 4
    case "G": return 5
    case "Z": return 6
    case "X": return 7
    case "C": return 8
    case "V": return 9
    case "B": return 11
    case "Q": return 12
    case "W": return 13
    case "E": return 14
    case "R": return 15
    case "Y": return 16
    case "T": return 17
    case "1": return 18
    case "2": return 19
    case "3": return 20
    case "4": return 21
    case "6": return 22
    case "5": return 23
    case "Equal": return 24
    case "9": return 25
    case "7": return 26
    case "Minus": return 27
    case "8": return 28
    case "0": return 29
    case "BracketRight": return 30
    case "O": return 31
    case "U": return 32
    case "BracketLeft": return 33
    case "I": return 34
    case "P": return 35
    case "Enter": return 36
    case "L": return 37
    case "J": return 38
    case "Quote": return 39
    case "K": return 40
    case "Semicolon": return 41
    case "Backslash": return 42
    case "Comma": return 43
    case "Slash": return 44
    case "N": return 45
    case "M": return 46
    case "Period": return 47
    case "Tab": return 48
    case "Space": return 49
    case "Backquote": return 50
    case "Backspace": return 51
    case "Escape": return 53
    case "F17": return 64
    case "F18": return 79
    case "F19": return 80
    case "F20": return 90
    case "F5": return 96
    case "F6": return 97
    case "F7": return 98
    case "F3": return 99
    case "F8": return 100
    case "F9": return 101
    case "F11": return 103
    case "F13": return 105
    case "F16": return 106
    case "F14": return 107
    case "F10": return 109
    case "F12": return 111
    case "F15": return 113
    case "Home": return 115
    case "PageUp": return 116
    case "Delete": return 117
    case "F4": return 118
    case "End": return 119
    case "F2": return 120
    case "PageDown": return 121
    case "F1": return 122
    case "Left", "ArrowLeft": return 123
    case "Right", "ArrowRight": return 124
    case "Down", "ArrowDown": return 125
    case "Up", "ArrowUp": return 126
    default:
        return nil
    }
}

func extractPhysMods(
    rawFlags: UInt64,
    eventKeyCode: CGKeyCode? = nil,
    isFlagsChanged: Bool = false,
    trackedFnDown: inout Bool
) -> PhysMod {
    var mods: PhysMod = []

    // On `.headInsertEventTap`, `CGEventSource.keyState(.combinedSessionState, key: kVKFunction)`
    // can still read `true` when `Fn` is physically released because the event hasn't updated
    // session state yet. Trust `rawFlags & maskSecondaryFn` authoritatively during `flagsChanged`.
    if isFlagsChanged {
        let fnNow = (rawFlags & CGEventFlags.maskSecondaryFn.rawValue) != 0
        trackedFnDown = fnNow
        if fnNow {
            mods.insert(.fn)
        }
    } else {
        let isSpuriousFnKey = eventKeyCode.map { kSpuriousFnKeyCodes.contains($0) } ?? false
        if isSpuriousFnKey {
            if trackedFnDown {
                mods.insert(.fn)
            }
        } else if (rawFlags & CGEventFlags.maskSecondaryFn.rawValue) != 0 {
            mods.insert(.fn)
        }
    }

    // Control
    if (rawFlags & kDeviceLControlMask) != 0 { mods.insert(.leftControl) }
    if (rawFlags & kDeviceRControlMask) != 0 { mods.insert(.rightControl) }
    if (rawFlags & CGEventFlags.maskControl.rawValue) != 0 && mods.intersection(.anyControl).isEmpty {
        if isFlagsChanged && eventKeyCode == kVKRightControl {
            mods.insert(.rightControl)
        } else if isFlagsChanged && eventKeyCode == kVKLeftControl {
            mods.insert(.leftControl)
        } else if CGEventSource.keyState(.combinedSessionState, key: kVKRightControl) {
            // Check right-side keycode exclusively before defaulting to left: legacy base
            // keycodes (55/56/58/59) can report true alongside right-side modifier presses.
            mods.insert(.rightControl)
        } else {
            mods.insert(.leftControl)
        }
    }

    // Option / Alt
    if (rawFlags & kDeviceLOptionMask) != 0 { mods.insert(.leftOption) }
    if (rawFlags & kDeviceROptionMask) != 0 { mods.insert(.rightOption) }
    if (rawFlags & CGEventFlags.maskAlternate.rawValue) != 0 && mods.intersection(.anyOption).isEmpty {
        if isFlagsChanged && eventKeyCode == kVKRightOption {
            mods.insert(.rightOption)
        } else if isFlagsChanged && eventKeyCode == kVKLeftOption {
            mods.insert(.leftOption)
        } else if CGEventSource.keyState(.combinedSessionState, key: kVKRightOption) {
            mods.insert(.rightOption)
        } else {
            mods.insert(.leftOption)
        }
    }

    // Shift
    if (rawFlags & kDeviceLShiftMask) != 0 { mods.insert(.leftShift) }
    if (rawFlags & kDeviceRShiftMask) != 0 { mods.insert(.rightShift) }
    if (rawFlags & CGEventFlags.maskShift.rawValue) != 0 && mods.intersection(.anyShift).isEmpty {
        if isFlagsChanged && eventKeyCode == kVKRightShift {
            mods.insert(.rightShift)
        } else if isFlagsChanged && eventKeyCode == kVKLeftShift {
            mods.insert(.leftShift)
        } else if CGEventSource.keyState(.combinedSessionState, key: kVKRightShift) {
            mods.insert(.rightShift)
        } else {
            mods.insert(.leftShift)
        }
    }

    // Command
    if (rawFlags & kDeviceLCommandMask) != 0 { mods.insert(.leftCommand) }
    if (rawFlags & kDeviceRCommandMask) != 0 { mods.insert(.rightCommand) }
    if (rawFlags & CGEventFlags.maskCommand.rawValue) != 0 && mods.intersection(.anyCommand).isEmpty {
        if isFlagsChanged && eventKeyCode == kVKRightCommand {
            mods.insert(.rightCommand)
        } else if isFlagsChanged && eventKeyCode == kVKLeftCommand {
            mods.insert(.leftCommand)
        } else if CGEventSource.keyState(.combinedSessionState, key: kVKRightCommand) {
            mods.insert(.rightCommand)
        } else {
            mods.insert(.leftCommand)
        }
    }

    return mods
}

enum ModifierTriggerKind {
    case doubleTap(ModRequirement)
    case modifierChord([ModRequirement])
    case keyCombo([ModRequirement], CGKeyCode)
}

final class ModifierTriggerSlot {
    let kind: ModifierTriggerKind
    let actionPrefix: String
    let isHoldMode: Bool

    private var unionAllowed: PhysMod = []
    private var isDown: Bool = false
    private var awaitingFullRelease: Bool = false
    private var contaminated: Bool = false
    private var downAt: TimeInterval = 0
    private var lastCleanTapReleaseAt: TimeInterval = 0
    private var holdActive: Bool = false
    private var holdStartedAt: TimeInterval = 0
    private var lastStateChangeAt: TimeInterval = 0
    private var holdWorkItem: DispatchWorkItem?
    private var consumedKeyDown: Bool = false

    init?(spec: String, actionPrefix: String, isHoldMode: Bool) {
        let trimmed = spec.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed == "none" {
            return nil
        }

        if trimmed.hasPrefix("DoubleTap:") {
            let modPart = String(trimmed.dropFirst("DoubleTap:".count))
            guard let req = ModRequirement.parse(modPart) else { return nil }
            self.kind = .doubleTap(req)
            self.unionAllowed = req.accepted
        } else if trimmed.hasPrefix("Modifier:") {
            let rest = String(trimmed.dropFirst("Modifier:".count))
            let tokens = rest.split(separator: "+").map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
            guard !tokens.isEmpty, tokens.count <= 5 else { return nil }
            var reqs: [ModRequirement] = []
            var union: PhysMod = []
            for tok in tokens {
                guard let req = ModRequirement.parse(tok) else { return nil }
                reqs.append(req)
                union.formUnion(req.accepted)
            }
            self.kind = .modifierChord(reqs)
            self.unionAllowed = union
        } else {
            // Extended key combo (e.g. Fn+Space, RightOption+D) or standalone F13..F20
            let parts = trimmed.split(separator: "+").map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
            guard let lastTok = parts.last, let keyCode = keyTokenToCGKeyCode(lastTok) else {
                return nil
            }
            var reqs: [ModRequirement] = []
            var union: PhysMod = []
            for modTok in parts.dropLast() {
                guard let req = ModRequirement.parse(modTok) else { return nil }
                reqs.append(req)
                union.formUnion(req.accepted)
            }
            self.kind = .keyCombo(reqs, keyCode)
            self.unionAllowed = union
        }

        self.actionPrefix = actionPrefix
        self.isHoldMode = isHoldMode
    }

    var isKeyCombo: Bool {
        if case .keyCombo = kind { return true }
        return false
    }

    var modifierRequirementCount: Int {
        switch kind {
        case .doubleTap: return 1
        case .modifierChord(let reqs): return reqs.count
        case .keyCombo(let reqs, _): return reqs.count
        }
    }

    func isChordSatisfied(by activeMods: PhysMod) -> Bool {
        guard case .modifierChord(let reqs) = kind else { return false }
        let allOk = reqs.allSatisfy { $0.isSatisfied(by: activeMods) }
        let noExtra = activeMods.subtracting(unionAllowed).isEmpty
        return allOk && noExtra
    }

    func suppressPendingHoldForSuperset() {
        if case .modifierChord = kind, !holdActive, (isDown || holdWorkItem != nil) {
            contaminated = true
            holdWorkItem?.cancel()
            holdWorkItem = nil
            touchStateChange()
        }
    }

    private func touchStateChange() {
        lastStateChangeAt = ProcessInfo.processInfo.systemUptime
    }

    /// Returns `true` when this slot matched and wants the keyDown event consumed.
    func onKeyDown(keyCode: CGKeyCode, activeMods: PhysMod, isAutoRepeat: Bool) -> Bool {
        switch kind {
        case .doubleTap(let req):
            // Only contaminate when the target modifier itself is currently held or in-flight.
            if (isDown || req.isSatisfied(by: activeMods)) && !holdActive {
                contaminated = true
                holdWorkItem?.cancel()
                holdWorkItem = nil
                touchStateChange()
            }
            lastCleanTapReleaseAt = 0
            return false

        case .modifierChord:
            if (isDown || !activeMods.intersection(unionAllowed).isEmpty) && !holdActive {
                contaminated = true
                holdWorkItem?.cancel()
                holdWorkItem = nil
                touchStateChange()
            }
            lastCleanTapReleaseAt = 0
            return false

        case .keyCombo(let reqs, let targetKeyCode):
            guard keyCode == targetKeyCode else { return false }
            let now = ProcessInfo.processInfo.systemUptime
            if holdActive && (now - holdStartedAt) > 180.0 {
                holdActive = false
                consumedKeyDown = false
            }
            var effectiveMods = activeMods
            if kSpuriousFnKeyCodes.contains(targetKeyCode) && !unionAllowed.contains(.fn) {
                effectiveMods.remove(.fn)
            }
            let allSatisfied = reqs.allSatisfy { $0.isSatisfied(by: effectiveMods) }
            let hasUnexpected = !effectiveMods.subtracting(unionAllowed).isEmpty
            guard allSatisfied && !hasUnexpected else { return false }

            if isAutoRepeat {
                return true
            }
            consumedKeyDown = true
            touchStateChange()
            if isHoldMode {
                if !holdActive {
                    holdActive = true
                    holdStartedAt = now
                    JSONOut.emit(["event": "\(actionPrefix)_down"])
                }
            } else {
                JSONOut.emit(["event": "\(actionPrefix)_toggle"])
            }
            return true
        }
    }

    /// Returns `true` when this slot matched and wants the keyUp event consumed.
    func onKeyUp(keyCode: CGKeyCode) -> Bool {
        guard case .keyCombo(_, let targetKeyCode) = kind, keyCode == targetKeyCode else {
            return false
        }
        var consumed = false
        if holdActive {
            holdActive = false
            touchStateChange()
            JSONOut.emit(["event": "\(actionPrefix)_up"])
            consumed = true
        }
        if consumedKeyDown {
            consumedKeyDown = false
            consumed = true
        }
        return consumed
    }

    func onFlagsChanged(activeMods: PhysMod) {
        switch kind {
        case .keyCombo(let reqs, _):
            // If user releases a required modifier before releasing the letter key in Hold mode,
            // end the hold cleanly instead of leaving dictation stuck open.
            if holdActive && !reqs.isEmpty && !reqs.allSatisfy({ $0.isSatisfied(by: activeMods) }) {
                holdActive = false
                touchStateChange()
                JSONOut.emit(["event": "\(actionPrefix)_up"])
            }
            return

        case .doubleTap(let req):
            let targetDown = req.isSatisfied(by: activeMods)
            let otherDown = !activeMods.subtracting(req.accepted).isEmpty

            if targetDown && !isDown {
                isDown = true
                downAt = ProcessInfo.processInfo.systemUptime
                contaminated = otherDown
                touchStateChange()

                if !contaminated && isHoldMode && lastCleanTapReleaseAt > 0 && (downAt - lastCleanTapReleaseAt) <= 0.42 {
                    let item = DispatchWorkItem { [weak self] in
                        guard let self = self else { return }
                        if self.isDown && !self.contaminated && !self.holdActive {
                            self.holdActive = true
                            self.holdStartedAt = ProcessInfo.processInfo.systemUptime
                            self.lastCleanTapReleaseAt = 0
                            self.touchStateChange()
                            JSONOut.emit(["event": "\(self.actionPrefix)_down"])
                        }
                    }
                    holdWorkItem = item
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.09, execute: item)
                }
            } else if targetDown && isDown {
                if otherDown && !holdActive {
                    contaminated = true
                    holdWorkItem?.cancel()
                    holdWorkItem = nil
                    lastCleanTapReleaseAt = 0
                    touchStateChange()
                }
            } else if !targetDown && isDown {
                let now = ProcessInfo.processInfo.systemUptime
                let duration = now - downAt
                holdWorkItem?.cancel()
                holdWorkItem = nil
                isDown = false

                if holdActive {
                    holdActive = false
                    JSONOut.emit(["event": "\(actionPrefix)_up"])
                } else if !contaminated {
                    if duration <= 0.42 {
                        if lastCleanTapReleaseAt > 0 && (downAt - lastCleanTapReleaseAt) <= 0.42 {
                            lastCleanTapReleaseAt = 0
                            if !isHoldMode {
                                JSONOut.emit(["event": "\(actionPrefix)_toggle"])
                            }
                        } else {
                            lastCleanTapReleaseAt = now
                        }
                    } else {
                        lastCleanTapReleaseAt = 0
                    }
                } else {
                    lastCleanTapReleaseAt = 0
                }
                contaminated = false
                touchStateChange()
            }

        case .modifierChord(let reqs):
            let allSatisfied = reqs.allSatisfy { $0.isSatisfied(by: activeMods) }
            let hasRelevantDown = !activeMods.intersection(unionAllowed).isEmpty
            let hasUnexpected = !activeMods.subtracting(unionAllowed).isEmpty

            if activeMods.isEmpty {
                holdWorkItem?.cancel()
                holdWorkItem = nil
                if holdActive {
                    holdActive = false
                    JSONOut.emit(["event": "\(actionPrefix)_up"])
                } else if isDown && !contaminated && !isHoldMode && !awaitingFullRelease {
                    let duration = ProcessInfo.processInfo.systemUptime - downAt
                    if duration <= 1.20 {
                        JSONOut.emit(["event": "\(actionPrefix)_toggle"])
                    }
                }
                isDown = false
                awaitingFullRelease = false
                contaminated = false
                lastStateChangeAt = 0
                return
            }

            if !hasRelevantDown && !holdActive {
                isDown = false
                awaitingFullRelease = false
                contaminated = false
            }

            if hasUnexpected {
                if !holdActive && (isDown || hasRelevantDown) {
                    contaminated = true
                    holdWorkItem?.cancel()
                    holdWorkItem = nil
                    touchStateChange()
                }
                return
            }

            if allSatisfied && !isDown && !awaitingFullRelease {
                isDown = true
                downAt = ProcessInfo.processInfo.systemUptime
                touchStateChange()
                if !contaminated && isHoldMode {
                    let delay: TimeInterval = reqs.count >= 2 ? 0.08 : 0.10
                    let item = DispatchWorkItem { [weak self] in
                        guard let self = self else { return }
                        if self.isDown && !self.contaminated && !self.holdActive {
                            self.holdActive = true
                            self.holdStartedAt = ProcessInfo.processInfo.systemUptime
                            self.touchStateChange()
                            JSONOut.emit(["event": "\(self.actionPrefix)_down"])
                        }
                    }
                    holdWorkItem = item
                    DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
                }
            } else if !allSatisfied && isDown {
                let duration = ProcessInfo.processInfo.systemUptime - downAt
                holdWorkItem?.cancel()
                holdWorkItem = nil
                isDown = false

                if holdActive {
                    holdActive = false
                    awaitingFullRelease = true
                    JSONOut.emit(["event": "\(actionPrefix)_up"])
                } else if !contaminated && !isHoldMode && !awaitingFullRelease {
                    if duration <= 1.20 {
                        awaitingFullRelease = true
                        JSONOut.emit(["event": "\(actionPrefix)_toggle"])
                    }
                }
                touchStateChange()
            }
        }
    }

    func cancelActiveHold() {
        holdWorkItem?.cancel()
        holdWorkItem = nil
        if holdActive {
            holdActive = false
            awaitingFullRelease = true
        }
        if isDown {
            contaminated = true
        }
        consumedKeyDown = false
        lastCleanTapReleaseAt = 0
        touchStateChange()
    }

    var isActiveOrDown: Bool {
        holdActive || isDown
    }

    func resetStuckModifierState() {
        if holdActive { return }
        holdWorkItem?.cancel()
        holdWorkItem = nil
        isDown = false
        awaitingFullRelease = false
        contaminated = false
        consumedKeyDown = false
        lastCleanTapReleaseAt = 0
        lastStateChangeAt = 0
    }

    func recoverStaleHoldIfReleased(now: TimeInterval) {
        switch kind {
        case .modifierChord, .doubleTap:
            if holdActive && (now - holdStartedAt) >= 1.5 {
                holdActive = false
                holdWorkItem?.cancel()
                holdWorkItem = nil
                isDown = false
                awaitingFullRelease = false
                contaminated = false
                consumedKeyDown = false
                lastCleanTapReleaseAt = 0
                lastStateChangeAt = 0
                JSONOut.emit(["event": "\(actionPrefix)_up"])
            }
        case .keyCombo:
            break
        }
    }

    func hasStuckState(now: TimeInterval, minStaleSecs: TimeInterval) -> Bool {
        if holdActive { return false }
        let dirty = isDown || awaitingFullRelease || contaminated || consumedKeyDown || lastCleanTapReleaseAt > 0
        return dirty && lastStateChangeAt > 0 && (now - lastStateChangeAt) >= minStaleSecs
    }

    var hasAnyDirtyOrActiveState: Bool {
        holdActive || isDown || awaitingFullRelease || contaminated || consumedKeyDown || lastCleanTapReleaseAt > 0
    }
}

final class ModifierHotkeyWatcher {
    let slots: [ModifierTriggerSlot]
    var eventTap: CFMachPort?
    var canConsumeEvents: Bool = false
    var dictationActive: Bool = false
    private var consumedEscapeKeyDown: Bool = false
    private var trackedFnDown: Bool = false

    init(slots: [ModifierTriggerSlot]) {
        self.slots = slots
    }

    var hasAnyDirtyOrActiveSlot: Bool {
        trackedFnDown || slots.contains(where: { $0.hasAnyDirtyOrActiveState })
    }

    func setDictationActive(_ active: Bool) {
        // Never call cancelActiveHold() on `dictation_active=0`: late `active=false` events
        // after transcription finishes would otherwise swallow the user's very next shortcut press.
        dictationActive = active
    }

    func cancelDictationSlots() {
        dictationActive = false
        for slot in slots where slot.actionPrefix.hasPrefix("voice") {
            slot.cancelActiveHold()
        }
    }

    func resetAfterWakeOrUnlock() {
        trackedFnDown = false
        consumedEscapeKeyDown = false
        let now = ProcessInfo.processInfo.systemUptime
        for slot in slots {
            slot.recoverStaleHoldIfReleased(now: now + 10.0)
            slot.resetStuckModifierState()
        }
        if let tap = eventTap {
            CGEvent.tapEnable(tap: tap, enable: true)
        }
    }

    func resetStuckStatesIfIdle(minStaleSecs: TimeInterval) {
        let now = ProcessInfo.processInfo.systemUptime
        for slot in slots {
            slot.recoverStaleHoldIfReleased(now: now)
            if slot.hasStuckState(now: now, minStaleSecs: minStaleSecs) {
                slot.resetStuckModifierState()
            }
        }
        if !slots.contains(where: { $0.isActiveOrDown }) {
            trackedFnDown = false
        }
    }

    func handleKeyDown(keyCode: CGKeyCode, rawFlags: UInt64, isAutoRepeat: Bool) -> Bool {
        if dictationActive && keyCode == kVKEscape {
            if !isAutoRepeat {
                dictationActive = false
                consumedEscapeKeyDown = true
                for slot in slots where slot.actionPrefix.hasPrefix("voice") {
                    slot.cancelActiveHold()
                }
                JSONOut.emit(["event": "dictation_escape"])
            }
            return true
        }
        if slots.isEmpty {
            return false
        }
        let active = extractPhysMods(
            rawFlags: rawFlags,
            eventKeyCode: keyCode,
            isFlagsChanged: false,
            trackedFnDown: &trackedFnDown
        )
        var consumed = false
        for slot in slots {
            if slot.onKeyDown(keyCode: keyCode, activeMods: active, isAutoRepeat: isAutoRepeat) {
                consumed = true
            }
        }
        return consumed
    }

    func handleKeyUp(keyCode: CGKeyCode) -> Bool {
        if keyCode == kVKEscape && consumedEscapeKeyDown {
            consumedEscapeKeyDown = false
            return true
        }
        if slots.isEmpty {
            return false
        }
        var consumed = false
        for slot in slots {
            if slot.onKeyUp(keyCode: keyCode) {
                consumed = true
            }
        }
        return consumed
    }

    func handleFlagsChanged(keyCode: CGKeyCode, rawFlags: UInt64) {
        if slots.isEmpty {
            return
        }
        let active = extractPhysMods(
            rawFlags: rawFlags,
            eventKeyCode: keyCode,
            isFlagsChanged: true,
            trackedFnDown: &trackedFnDown
        )
        let maxSatisfiedChordLen = slots
            .filter { $0.isChordSatisfied(by: active) }
            .map { $0.modifierRequirementCount }
            .max() ?? 0
        if maxSatisfiedChordLen >= 2 {
            for slot in slots where slot.modifierRequirementCount < maxSatisfiedChordLen {
                slot.suppressPendingHoldForSuperset()
            }
        }
        for slot in slots {
            slot.onFlagsChanged(activeMods: active)
        }
    }
}

func nsModifiersToCGMask(_ flags: NSEvent.ModifierFlags) -> UInt64 {
    var mask: UInt64 = UInt64(flags.rawValue) & 0xFFFF
    if flags.contains(.option) { mask |= CGEventFlags.maskAlternate.rawValue }
    if flags.contains(.command) { mask |= CGEventFlags.maskCommand.rawValue }
    if flags.contains(.control) { mask |= CGEventFlags.maskControl.rawValue }
    if flags.contains(.shift) { mask |= CGEventFlags.maskShift.rawValue }
    if flags.contains(.function) { mask |= CGEventFlags.maskSecondaryFn.rawValue }
    return mask
}

func handleWatchHotkey(hoverSpec: String, voiceSpec: String, voiceContextSpec: String, voiceMode: String, watchEscape: Bool = false) {
    var slots: [ModifierTriggerSlot] = []
    if let h = ModifierTriggerSlot(spec: hoverSpec, actionPrefix: "hover", isHoldMode: false) {
        slots.append(h)
    }
    let isHold = voiceMode.lowercased() == "hold"
    if let v = ModifierTriggerSlot(spec: voiceSpec, actionPrefix: "voice", isHoldMode: isHold) {
        slots.append(v)
    }
    if let vc = ModifierTriggerSlot(spec: voiceContextSpec, actionPrefix: "voice_context", isHoldMode: isHold) {
        slots.append(vc)
    }
    if slots.isEmpty && !watchEscape {
        JSONOut.emit(["event": "idle", "reason": "no_modifier_slots"])
        return
    }

    let watcher = ModifierHotkeyWatcher(slots: slots)

    // Listen for live `dictation_active=1|0` and `dictation_cancel` lines; exit cleanly when parent closes stdin pipe
    DispatchQueue.global(qos: .utility).async {
        var lineBuffer = Data()
        while true {
            let chunk = FileHandle.standardInput.availableData
            if chunk.isEmpty {
                exit(0)
            }
            lineBuffer.append(chunk)
            while let nlIdx = lineBuffer.firstIndex(of: 0x0A) {
                let lineData = lineBuffer.subdata(in: lineBuffer.startIndex..<nlIdx)
                lineBuffer.removeSubrange(lineBuffer.startIndex...nlIdx)
                if let rawLine = String(data: lineData, encoding: .utf8) {
                    let trimmed = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
                    if trimmed == "dictation_active=1" {
                        DispatchQueue.main.async {
                            watcher.setDictationActive(true)
                        }
                    } else if trimmed == "dictation_active=0" {
                        DispatchQueue.main.async {
                            watcher.setDictationActive(false)
                        }
                    } else if trimmed == "dictation_cancel" {
                        DispatchQueue.main.async {
                            watcher.cancelDictationSlots()
                        }
                    }
                }
            }
        }
    }

    let allRelevantModMask: UInt64 =
        CGEventFlags.maskShift.rawValue |
        CGEventFlags.maskControl.rawValue |
        CGEventFlags.maskAlternate.rawValue |
        CGEventFlags.maskCommand.rawValue |
        CGEventFlags.maskSecondaryFn.rawValue

    let watchdogTimer = DispatchSource.makeTimerSource(queue: .main)
    watchdogTimer.schedule(deadline: .now() + 4.0, repeating: 4.0, leeway: .milliseconds(1500))
    watchdogTimer.setEventHandler {
        if let tap = watcher.eventTap {
            if !CGEvent.tapIsEnabled(tap: tap) {
                CGEvent.tapEnable(tap: tap, enable: true)
                JSONOut.emit(["event": "tap_reenabled", "source": "watchdog"])
            }
        } else if AXIsProcessTrusted() {
            // Accessibility permission was just granted while running on NSEvent fallback: upgrade to CGEventTap
            JSONOut.emit(["event": "upgrade_needed"])
            exit(0)
        }
        if watcher.hasAnyDirtyOrActiveSlot {
            let sessionFlags = CGEventSource.flagsState(.combinedSessionState).rawValue
            if (sessionFlags & allRelevantModMask) == 0 {
                watcher.resetStuckStatesIfIdle(minStaleSecs: 3.0)
            }
        }
    }
    watchdogTimer.resume()

    let wakeObs = NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.didWakeNotification,
        object: nil,
        queue: .main
    ) { _ in
        watcher.resetAfterWakeOrUnlock()
    }
    let sessionObs = NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.sessionDidBecomeActiveNotification,
        object: nil,
        queue: .main
    ) { _ in
        watcher.resetAfterWakeOrUnlock()
    }
    let unlockObs = DistributedNotificationCenter.default().addObserver(
        forName: NSNotification.Name("com.apple.screenIsUnlocked"),
        object: nil,
        queue: .main
    ) { _ in
        watcher.resetAfterWakeOrUnlock()
    }

    let wantsActiveTap = slots.contains { $0.isKeyCombo } || watchEscape
    var eventMask: CGEventMask = (CGEventMask(1) << CGEventType.keyDown.rawValue)
    if !slots.isEmpty {
        eventMask |= (CGEventMask(1) << CGEventType.flagsChanged.rawValue)
    }
    if wantsActiveTap {
        eventMask |= (CGEventMask(1) << CGEventType.keyUp.rawValue)
    }
    let userInfo = Unmanaged.passUnretained(watcher).toOpaque()

    let callback: CGEventTapCallBack = { _, type, event, refcon in
        guard let refcon = refcon else {
            return Unmanaged.passUnretained(event)
        }
        let w = Unmanaged<ModifierHotkeyWatcher>.fromOpaque(refcon).takeUnretainedValue()
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            if let tap = w.eventTap {
                CGEvent.tapEnable(tap: tap, enable: true)
                JSONOut.emit(["event": "tap_reenabled", "source": "callback"])
            }
            return Unmanaged.passUnretained(event)
        }
        if type == .keyDown {
            let keyCode = CGKeyCode(event.getIntegerValueField(.keyboardEventKeycode) & 0xFFFF)
            let isRepeat = event.getIntegerValueField(.keyboardEventAutorepeat) != 0
            let consumed = w.handleKeyDown(keyCode: keyCode, rawFlags: event.flags.rawValue, isAutoRepeat: isRepeat)
            if w.canConsumeEvents && consumed {
                return nil
            }
        } else if type == .keyUp {
            let keyCode = CGKeyCode(event.getIntegerValueField(.keyboardEventKeycode) & 0xFFFF)
            let consumed = w.handleKeyUp(keyCode: keyCode)
            if w.canConsumeEvents && consumed {
                return nil
            }
        } else if type == .flagsChanged {
            let keyCode = CGKeyCode(event.getIntegerValueField(.keyboardEventKeycode) & 0xFFFF)
            w.handleFlagsChanged(keyCode: keyCode, rawFlags: event.flags.rawValue)
        }
        return Unmanaged.passUnretained(event)
    }

    var createdTap: CFMachPort? = nil
    var backendName = "cgevent_tap"
    if wantsActiveTap {
        if let activeTap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: eventMask,
            callback: callback,
            userInfo: userInfo
        ) {
            createdTap = activeTap
            watcher.canConsumeEvents = true
            backendName = "cgevent_default_tap"
        }
    }
    if createdTap == nil {
        createdTap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .listenOnly,
            eventsOfInterest: eventMask,
            callback: callback,
            userInfo: userInfo
        )
        watcher.canConsumeEvents = false
    }

    if let tap = createdTap, let runLoopSource = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0) {
        watcher.eventTap = tap
        CFRunLoopAddSource(CFRunLoopGetMain(), runLoopSource, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)
        JSONOut.emit(["event": "ready", "backend": backendName])
        CFRunLoopRun()
    } else {
        // Fallback when Accessibility permission is not yet granted: NSEvent global monitor
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        var matchMask: NSEvent.EventTypeMask = [.keyDown]
        if !slots.isEmpty {
            matchMask.insert(.flagsChanged)
        }
        if wantsActiveTap {
            matchMask.insert(.keyUp)
        }
        NSEvent.addGlobalMonitorForEvents(matching: matchMask) { ev in
            if ev.type == .keyDown {
                _ = watcher.handleKeyDown(
                    keyCode: CGKeyCode(ev.keyCode),
                    rawFlags: nsModifiersToCGMask(ev.modifierFlags),
                    isAutoRepeat: ev.isARepeat
                )
            } else if ev.type == .keyUp {
                _ = watcher.handleKeyUp(keyCode: CGKeyCode(ev.keyCode))
            } else if ev.type == .flagsChanged {
                watcher.handleFlagsChanged(
                    keyCode: CGKeyCode(ev.keyCode),
                    rawFlags: nsModifiersToCGMask(ev.modifierFlags)
                )
            }
        }
        JSONOut.emit(["event": "ready", "backend": "nsevent_global"])
        app.run()
    }

    _ = (watchdogTimer, wakeObs, sessionObs, unlockObs)
}

// ============================================================================
// System Output Audio Ducking / Muting (`audio-duck` / `audio-restore`)
// Universally ducks or mutes macOS default output volume (Apple Music, Spotify,
// YouTube, browser playback, etc.) via CoreAudio + AudioToolbox without touching
// the microphone input device.
// ============================================================================

private func defaultOutputAudioDeviceID() -> AudioDeviceID {
    var deviceID = AudioDeviceID(0)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultOutputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    let status = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &size,
        &deviceID
    )
    return status == noErr ? deviceID : 0
}

private func isAudioPropertySettable(_ deviceID: AudioDeviceID, address: inout AudioObjectPropertyAddress) -> Bool {
    guard AudioObjectHasProperty(deviceID, &address) else { return false }
    var settable = DarwinBoolean(false)
    let status = AudioObjectIsPropertySettable(deviceID, &address, &settable)
    return status == noErr && settable.boolValue
}

private func getOutputDeviceMute(_ deviceID: AudioDeviceID) -> Bool? {
    for element in [kAudioObjectPropertyElementMain, AudioObjectPropertyElement(1), AudioObjectPropertyElement(2)] {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyMute,
            mScope: kAudioDevicePropertyScopeOutput,
            mElement: element
        )
        guard AudioObjectHasProperty(deviceID, &addr) else { continue }
        var mutedVal: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        if AudioObjectGetPropertyData(deviceID, &addr, 0, nil, &size, &mutedVal) == noErr {
            return mutedVal != 0
        }
    }
    return nil
}

private func setOutputDeviceMute(_ deviceID: AudioDeviceID, muted: Bool) -> Bool {
    var muteVal: UInt32 = muted ? 1 : 0
    let size = UInt32(MemoryLayout<UInt32>.size)
    var mainAddr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyMute,
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain
    )
    if isAudioPropertySettable(deviceID, address: &mainAddr) {
        if AudioObjectSetPropertyData(deviceID, &mainAddr, 0, nil, size, &muteVal) == noErr {
            return true
        }
    }
    var setAny = false
    for ch in [AudioObjectPropertyElement(1), AudioObjectPropertyElement(2)] {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyMute,
            mScope: kAudioDevicePropertyScopeOutput,
            mElement: ch
        )
        if isAudioPropertySettable(deviceID, address: &addr) {
            if AudioObjectSetPropertyData(deviceID, &addr, 0, nil, size, &muteVal) == noErr {
                setAny = true
            }
        }
    }
    return setAny
}

private func getOutputDeviceVolume(_ deviceID: AudioDeviceID) -> Float32? {
    var vmvAddr = AudioObjectPropertyAddress(
        mSelector: AudioObjectPropertySelector(kAudioHardwareServiceDeviceProperty_VirtualMainVolume),
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain
    )
    if AudioObjectHasProperty(deviceID, &vmvAddr) {
        var vol: Float32 = 0
        var size = UInt32(MemoryLayout<Float32>.size)
        if AudioObjectGetPropertyData(deviceID, &vmvAddr, 0, nil, &size, &vol) == noErr {
            return vol
        }
    }
    for element in [kAudioObjectPropertyElementMain, AudioObjectPropertyElement(1), AudioObjectPropertyElement(2)] {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyVolumeScalar,
            mScope: kAudioDevicePropertyScopeOutput,
            mElement: element
        )
        guard AudioObjectHasProperty(deviceID, &addr) else { continue }
        var vol: Float32 = 0
        var size = UInt32(MemoryLayout<Float32>.size)
        if AudioObjectGetPropertyData(deviceID, &addr, 0, nil, &size, &vol) == noErr {
            return vol
        }
    }
    return nil
}

private func setOutputDeviceVolume(_ deviceID: AudioDeviceID, volume: Float32) -> Bool {
    var clamped = max(Float32(0.0), min(Float32(1.0), volume))
    let size = UInt32(MemoryLayout<Float32>.size)
    var vmvAddr = AudioObjectPropertyAddress(
        mSelector: AudioObjectPropertySelector(kAudioHardwareServiceDeviceProperty_VirtualMainVolume),
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain
    )
    if isAudioPropertySettable(deviceID, address: &vmvAddr) {
        if AudioObjectSetPropertyData(deviceID, &vmvAddr, 0, nil, size, &clamped) == noErr {
            return true
        }
    }
    var mainAddr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyVolumeScalar,
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain
    )
    if isAudioPropertySettable(deviceID, address: &mainAddr) {
        if AudioObjectSetPropertyData(deviceID, &mainAddr, 0, nil, size, &clamped) == noErr {
            return true
        }
    }
    var setAny = false
    for ch in [AudioObjectPropertyElement(1), AudioObjectPropertyElement(2)] {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyVolumeScalar,
            mScope: kAudioDevicePropertyScopeOutput,
            mElement: ch
        )
        if isAudioPropertySettable(deviceID, address: &addr) {
            if AudioObjectSetPropertyData(deviceID, &addr, 0, nil, size, &clamped) == noErr {
                setAny = true
            }
        }
    }
    return setAny
}

func handleAudioDuck(mode: String) {
    let normMode = mode.lowercased() == "mute" ? "mute" : "duck"
    let deviceID = defaultOutputAudioDeviceID()
    guard deviceID != 0 else {
        let payload: [String: Any] = [
            "changed": false,
            "device_id": 0,
            "prev_volume": 0.0,
            "prev_muted": false,
            "applied_mode": normMode
        ]
        JSONOut.emit(payload)
        return
    }

    let prevMuted = getOutputDeviceMute(deviceID) ?? false
    let prevVolume = getOutputDeviceVolume(deviceID) ?? 0.0

    // Never touch already-muted audio so we never accidentally unmute on restore
    if prevMuted {
        let payload: [String: Any] = [
            "changed": false,
            "device_id": Int(deviceID),
            "prev_volume": Double(prevVolume),
            "prev_muted": true,
            "applied_mode": normMode
        ]
        JSONOut.emit(payload)
        return
    }

    if normMode == "mute" {
        var changed = setOutputDeviceMute(deviceID, muted: true)
        var applied = "mute"
        if !changed && prevVolume > 0.01 {
            changed = setOutputDeviceVolume(deviceID, volume: 0.0)
            if changed { applied = "duck" }
        }
        let payload: [String: Any] = [
            "changed": changed,
            "device_id": Int(deviceID),
            "prev_volume": Double(prevVolume),
            "prev_muted": false,
            "applied_mode": applied
        ]
        JSONOut.emit(payload)
        return
    }

    // Duck mode: lower volume to at most 15% (or 35% of current if already quiet), skipping near-silent output
    guard prevVolume > 0.05 else {
        let payload: [String: Any] = [
            "changed": false,
            "device_id": Int(deviceID),
            "prev_volume": Double(prevVolume),
            "prev_muted": false,
            "applied_mode": "duck"
        ]
        JSONOut.emit(payload)
        return
    }
    let duckTarget = max(Float32(0.02), min(Float32(0.15), prevVolume * Float32(0.35)))
    let changed = setOutputDeviceVolume(deviceID, volume: duckTarget)
    let payload: [String: Any] = [
        "changed": changed,
        "device_id": Int(deviceID),
        "prev_volume": Double(prevVolume),
        "prev_muted": false,
        "applied_mode": "duck"
    ]
    JSONOut.emit(payload)
}

func handleAudioRestore(deviceIdArg: UInt32, prevVolume: Float32, prevMuted: Bool, mode: String) {
    var targetDevice = AudioDeviceID(deviceIdArg)
    if targetDevice == 0 {
        targetDevice = defaultOutputAudioDeviceID()
    }
    guard targetDevice != 0 else {
        JSONOut.emit(["ok": false])
        return
    }

    let normMode = mode.lowercased() == "mute" ? "mute" : "duck"
    var ok = false
    if normMode == "mute" {
        ok = setOutputDeviceMute(targetDevice, muted: prevMuted)
        if !ok && prevVolume > 0.0 {
            ok = setOutputDeviceVolume(targetDevice, volume: prevVolume)
        }
    } else {
        ok = setOutputDeviceVolume(targetDevice, volume: prevVolume)
    }
    // Fallback to current default output device if saved device ID disconnected mid-dictation
    if !ok {
        let fallbackDev = defaultOutputAudioDeviceID()
        if fallbackDev != 0 && fallbackDev != targetDevice {
            if normMode == "mute" {
                ok = setOutputDeviceMute(fallbackDev, muted: prevMuted)
            } else {
                ok = setOutputDeviceVolume(fallbackDev, volume: prevVolume)
            }
        }
    }
    JSONOut.emit(["ok": ok])
}

// ============================================================================
// In-App Meeting Auto-Mute via macOS Accessibility (`meeting-mute` / `meeting-unmute`)
// Mutes the user inside Zoom, Microsoft Teams, Google Meet, Slack Huddle,
// FaceTime, Webex, or Discord WITHOUT muting the macOS hardware microphone so
// backtext dictation stays active. Strictly verifies current state first so an
// already-muted user is NEVER accidentally unmuted.
// ============================================================================

private enum MeetingMuteState {
    case currentlyUnmuted
    case currentlyMuted
}

private struct MeetingControlMatch {
    let element: AXUIElement
    let state: MeetingMuteState
    let method: String
}

private let kNativeMeetingBundlePrefixes: [String] = [
    "us.zoom.xos",
    "com.microsoft.teams",
    "com.apple.facetime",
    "com.tinyspeck.slackmacgap",
    "com.hnc.discord",
    "com.cisco.webex",
    "com.webex.",
    "app.tuple.",
    "com.around.",
    "com.loom.desktop"
]

private let kBrowserBundleIDs: Set<String> = [
    "com.google.chrome",
    "com.google.chrome.canary",
    "org.chromium.chromium",
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.kagi.kagimacos",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "com.brave.browser",
    "com.brave.browser.nightly",
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.dev",
    "com.microsoft.edgemac.beta",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "org.mozilla.librewolf",
    "app.zen-browser.zen"
]

private let kBrowserPWAPrefixes: [String] = [
    "com.google.chrome.app.",
    "com.microsoft.edgemac.app.",
    "com.brave.browser.app.",
    "com.apple.safari.webapp.",
    "org.chromium.chromium.app."
]

private func isNativeMeetingBundle(_ bundleID: String) -> Bool {
    let b = bundleID.lowercased()
    return kNativeMeetingBundlePrefixes.contains { b.hasPrefix($0) }
}

private func isBrowserBundle(_ bundleID: String) -> Bool {
    let b = bundleID.lowercased()
    if kBrowserBundleIDs.contains(b) {
        return true
    }
    return kBrowserPWAPrefixes.contains { b.hasPrefix($0) }
}

private func isMeetingURL(_ rawUrl: String) -> Bool {
    let u = rawUrl.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !u.isEmpty else { return false }
    let urlHints = [
        "teams.microsoft",
        "teams.live",
        "teams.cloud.microsoft",
        "meet.google.com/",
        "zoom.us/j/",
        "zoom.us/wc/",
        "app.zoom.us",
        "whereby.com",
        "meet.jit.si",
        "webex.com",
        "app.slack.com",
        "discord.com/channels",
        "riverside.fm",
        "gather.town"
    ]
    return urlHints.contains { u.contains($0) }
}

private func isMeetingBrowserWindowTitle(_ title: String) -> Bool {
    let t = title.lowercased()
    let hints = [
        "google meet",
        "meet -",
        "meet –",
        "meet.google.com",
        "microsoft teams",
        "teams.microsoft.com",
        "teams.live.com",
        "teams.cloud.microsoft",
        "| teams",
        "besprechung",
        "zoom meeting",
        "zoom workplace",
        "webex",
        "huddle",
        "slack",
        "discord",
        "whereby",
        "jitsi",
        "riverside",
        "gather",
        "around",
        "call with",
        "anruf"
    ]
    return hints.contains { t.contains($0) }
}

private func axBoolAttr(_ el: AXUIElement, _ attr: String) -> Bool? {
    var val: AnyObject?
    guard AXUIElementCopyAttributeValue(el, attr as CFString, &val) == .success else { return nil }
    if let b = val as? Bool { return b }
    if let n = val as? NSNumber { return n.boolValue }
    return nil
}

private func axIntAttr(_ el: AXUIElement, _ attr: String) -> Int? {
    var val: AnyObject?
    guard AXUIElementCopyAttributeValue(el, attr as CFString, &val) == .success else { return nil }
    if let n = val as? NSNumber { return n.intValue }
    if let i = val as? Int { return i }
    return nil
}

private func axElementArray(_ el: AXUIElement, _ attr: String) -> [AXUIElement] {
    var val: AnyObject?
    guard AXUIElementCopyAttributeValue(el, attr as CFString, &val) == .success,
          let arr = val as? [AXUIElement] else {
        return []
    }
    return arr
}

private func classifyMeetingMuteLabel(
    rawLabel: String,
    valueInt: Int?,
    markChar: String?,
    isBrowser: Bool,
    windowLooksLikeMeeting: Bool
) -> MeetingMuteState? {
    let label = rawLabel
        .replacingOccurrences(of: "\u{00a0}", with: " ")
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
    guard !label.isEmpty, label.count <= 110 else { return nil }

    let exclusions = [
        "video", "camera", "kamera", "screen", "bildschirm", "share", "teilen",
        "tab", "site", "website", "channel", "kanal", "server", "deafen", "taub",
        "speaker", "lautsprecher", "output", "ausgabe", "notification", "benachrichtigung",
        "everyone", "all participants", "alle teilnehmer", "alle stummschalten", "mute all",
        "audio settings", "audioeinstellungen", "microphone settings", "mikrofoneinstellungen",
        "microphone options", "mikrofonoptionen", "geräteeinstellungen", "device settings",
        "open device settings", "audio device", "dropdown",
        "select a microphone", "mikrofon auswählen", "more options", "weitere optionen",
        "chat", "message", "nachricht", "volume", "lautstärke", "sound", "music", "musik"
    ]
    if exclusions.contains(where: { label.contains($0) }) {
        return nil
    }

    let unmutePhrases = [
        "unmute",
        "unmute mic",
        "unmute microphone",
        "unmute audio",
        "unmute my audio",
        "turn on microphone",
        "turn on mic",
        "enable microphone",
        "enable mic",
        "stummschaltung aufheben",
        "stummschaltung deaktivieren",
        "stumm aufheben",
        "stumm deaktivieren",
        "entstummen",
        "mikrofon aktivieren",
        "mikrofon einschalten",
        "audio aktivieren",
        "ton aktivieren",
        "ton einschalten",
        "mikrofon an"
    ]
    if unmutePhrases.contains(where: { label.contains($0) }) {
        return .currentlyMuted
    }

    let strongMicMutePhrases = [
        "turn off microphone",
        "turn off mic",
        "disable microphone",
        "disable mic",
        "mute microphone",
        "mute mic",
        "mute my audio",
        "mute audio",
        "stumm schalten",
        "mikrofon deaktivieren",
        "mikrofon ausschalten",
        "mikrofon stummschalten",
        "audio stummschalten",
        "ton stummschalten",
        "ton ausschalten",
        "ton aus",
        "mikrofon aus"
    ]
    let genericMutePhrases = [
        "mute",
        "stummschalten",
        "stumm"
    ]

    let matchesStrongMic = strongMicMutePhrases.contains(where: { label.contains($0) })
    let matchesGenericMute = genericMutePhrases.contains { phrase in
        label == phrase
            || label.hasPrefix("\(phrase) ")
            || label.hasPrefix("\(phrase)(")
            || label.hasPrefix("\(phrase),")
    }

    if !matchesStrongMic {
        if !matchesGenericMute {
            return nil
        }
        // On browsers, generic "Mute" without a confirmed meeting window could be a YouTube player
        if isBrowser && !windowLooksLikeMeeting {
            return nil
        }
    }

    // Checkmark on menu item (e.g. FaceTime Video -> Mute) or checked toggle button (Discord/FaceTime)
    if let mark = markChar?.trimmingCharacters(in: .whitespacesAndNewlines), !mark.isEmpty {
        return .currentlyMuted
    }
    if valueInt == 1 {
        return .currentlyMuted
    }
    return .currentlyUnmuted
}

private func findMenuBarMuteControl(appEl: AXUIElement) -> MeetingControlMatch? {
    var menuBarRef: AnyObject?
    guard AXUIElementCopyAttributeValue(appEl, "AXMenuBar" as CFString, &menuBarRef) == .success,
          let menuBar = menuBarRef else {
        return nil
    }
    let menuBarEl = menuBar as! AXUIElement
    let topItems = axElementArray(menuBarEl, kAXChildrenAttribute)

    var fallbackMuted: MeetingControlMatch? = nil
    for (idx, topItem) in topItems.enumerated() {
        // Skip Apple menu (index 0)
        if idx == 0 { continue }
        let menus = axElementArray(topItem, kAXChildrenAttribute)
        for menu in menus {
            let items = axElementArray(menu, kAXChildrenAttribute)
            for item in items.prefix(40) {
                if axBoolAttr(item, "AXEnabled") == false { continue }
                let title = axStringAttr(item, kAXTitleAttribute) ?? ""
                let mark = axStringAttr(item, "AXMenuItemMarkChar")
                if let state = classifyMeetingMuteLabel(
                    rawLabel: title,
                    valueInt: nil,
                    markChar: mark,
                    isBrowser: false,
                    windowLooksLikeMeeting: true
                ) {
                    let match = MeetingControlMatch(element: item, state: state, method: "ax_menubar")
                    if state == .currentlyUnmuted {
                        return match
                    }
                    if fallbackMuted == nil {
                        fallbackMuted = match
                    }
                }
            }
        }
    }
    return fallbackMuted
}

private func collectWebAreas(in window: AXUIElement) -> [AXUIElement] {
    var areas: [AXUIElement] = []
    var queue: [(AXUIElement, Int)] = [(window, 0)]
    var head = 0
    var visited = 0
    let maxNodes = 260
    let maxDepth = 10
    let skipRoles: Set<String> = [
        "AXToolbar", "AXMenuBar", "AXMenu", "AXMenuItem",
        "AXButton", "AXStaticText", "AXImage", "AXTextField",
        "AXComboBox", "AXCheckBox", "AXPopUpButton"
    ]

    while head < queue.count && visited < maxNodes {
        let (node, depth) = queue[head]
        head += 1
        visited += 1

        let role = axStringAttr(node, kAXRoleAttribute) ?? ""
        if role == "AXWebArea" {
            areas.append(node)
            continue
        }
        if skipRoles.contains(role) || depth >= maxDepth {
            continue
        }
        let children = axElementArray(node, kAXChildrenAttribute)
        for child in children.prefix(35) {
            if queue.count >= maxNodes * 2 { break }
            queue.append((child, depth + 1))
        }
    }
    return areas
}

private func buttonFallbackChildLabels(_ node: AXUIElement) -> [String] {
    var labels: [String] = []
    for child in axElementArray(node, kAXChildrenAttribute).prefix(4) {
        let role = axStringAttr(child, kAXRoleAttribute) ?? ""
        if role == "AXStaticText" || role == "AXGroup" {
            if let v = axStringAttr(child, kAXValueAttribute), !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                labels.append(v)
            }
            if let t = axStringAttr(child, kAXTitleAttribute), !t.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                labels.append(t)
            }
            if let d = axStringAttr(child, kAXDescriptionAttribute), !d.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                labels.append(d)
            }
        }
    }
    return labels
}

private func findWindowMuteControl(
    appEl: AXUIElement,
    isBrowser: Bool,
    confirmedMeetingTitles: [String] = []
) -> MeetingControlMatch? {
    // Enable Chromium/Electron/WebKit accessibility tree so Google Meet, Teams, Slack, Discord expose controls
    _ = AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    _ = AXUIElementSetAttributeValue(appEl, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)

    var windows = axElementArray(appEl, "AXWindows")
    var focusedRef: AnyObject?
    if AXUIElementCopyAttributeValue(appEl, "AXFocusedWindow" as CFString, &focusedRef) == .success,
       let focusedWin = focusedRef {
        let winEl = focusedWin as! AXUIElement
        if !windows.contains(where: { CFEqual($0, winEl) }) {
            windows.insert(winEl, at: 0)
        } else {
            windows.removeAll(where: { CFEqual($0, winEl) })
            windows.insert(winEl, at: 0)
        }
    }

    let lowerHints = confirmedMeetingTitles
        .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        .filter { !$0.isEmpty }
    let windowMatchesHint: (String) -> Bool = { title in
        let t = title.lowercased()
        if isMeetingBrowserWindowTitle(title) {
            return true
        }
        return lowerHints.contains { t.contains($0) }
    }

    // Prioritize windows whose title or confirmed tab hint matches a meeting when scanning browsers
    let orderedWindows = windows.prefix(10).sorted { lhs, rhs in
        let lt = axStringAttr(lhs, kAXTitleAttribute) ?? ""
        let rt = axStringAttr(rhs, kAXTitleAttribute) ?? ""
        let lm = windowMatchesHint(lt)
        let rm = windowMatchesHint(rt)
        return lm && !rm
    }

    // Cold browser accessibility trees (especially Chromium/Edge) may need a brief moment to populate AXWebArea children
    if isBrowser && !orderedWindows.isEmpty {
        for attempt in 0...2 {
            let hasPopulatedWebArea = orderedWindows.prefix(2).contains { win in
                let areas = collectWebAreas(in: win)
                return areas.contains { !axElementArray($0, kAXChildrenAttribute).isEmpty }
            }
            if hasPopulatedWebArea {
                break
            }
            if attempt < 2 {
                Thread.sleep(forTimeInterval: 0.08)
            }
        }
    }

    var fallbackMuted: MeetingControlMatch? = nil
    let winScanLimit = isBrowser ? 6 : 4
    for win in orderedWindows.prefix(winScanLimit) {
        let winTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
        let titleMatched = windowMatchesHint(winTitle)
        let webAreas = isBrowser ? collectWebAreas(in: win) : []
        let urlMatched = webAreas.contains { area in
            if let u = axStringAttr(area, "AXURL") {
                return isMeetingURL(u)
            }
            return false
        }
        var windowLooksLikeMeeting = !isBrowser || titleMatched || urlMatched

        var queue: [(AXUIElement, Int)] = []
        let maxNodes: Int
        let maxDepth: Int
        let childCap: Int
        if isBrowser && !webAreas.isEmpty {
            queue = webAreas.map { ($0, 0) }
            maxNodes = 2400
            maxDepth = 28
            childCap = 80
        } else if isBrowser {
            queue = [(win, 0)]
            maxNodes = 1600
            maxDepth = 24
            childCap = 60
        } else {
            queue = [(win, 0)]
            maxNodes = 800
            maxDepth = 20
            childCap = 50
        }

        var head = 0
        var visited = 0

        while head < queue.count && visited < maxNodes {
            let (node, depth) = queue[head]
            head += 1
            visited += 1

            let role = axStringAttr(node, kAXRoleAttribute) ?? ""
            if isBrowser && role == "AXWebArea" && !windowLooksLikeMeeting {
                if let u = axStringAttr(node, "AXURL"), isMeetingURL(u) {
                    windowLooksLikeMeeting = true
                }
            }
            if role == "AXButton" || role == "AXCheckBox" {
                if axBoolAttr(node, "AXEnabled") != false {
                    var candidates = [
                        axStringAttr(node, kAXDescriptionAttribute),
                        axStringAttr(node, kAXTitleAttribute),
                        axStringAttr(node, "AXHelp")
                    ].compactMap { $0 }.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

                    if candidates.isEmpty {
                        candidates = buttonFallbackChildLabels(node)
                    }

                    let valInt = axIntAttr(node, kAXValueAttribute)
                    for label in candidates {
                        if let state = classifyMeetingMuteLabel(
                            rawLabel: label,
                            valueInt: valInt,
                            markChar: nil,
                            isBrowser: isBrowser,
                            windowLooksLikeMeeting: windowLooksLikeMeeting
                        ) {
                            let match = MeetingControlMatch(element: node, state: state, method: "ax_window")
                            if state == .currentlyUnmuted {
                                return match
                            }
                            if fallbackMuted == nil {
                                fallbackMuted = match
                            }
                        }
                    }
                }
            }

            if depth < maxDepth && role != "AXStaticText" && role != "AXImage" {
                let children = axElementArray(node, kAXChildrenAttribute)
                for child in children.prefix(childCap) {
                    if queue.count >= maxNodes * 2 { break }
                    queue.append((child, depth + 1))
                }
            }
        }
    }
    return fallbackMuted
}

private func findMeetingMuteControl(
    pid: Int32,
    bundleID: String,
    preferredMethod: String? = nil,
    confirmedMeetingTitles: [String] = []
) -> MeetingControlMatch? {
    let appEl = AXUIElementCreateApplication(pid)
    let isBrowser = isBrowserBundle(bundleID)

    if preferredMethod == "ax_window" {
        if let m = findWindowMuteControl(
            appEl: appEl,
            isBrowser: isBrowser,
            confirmedMeetingTitles: confirmedMeetingTitles
        ) {
            return m
        }
        if !isBrowser {
            return findMenuBarMuteControl(appEl: appEl)
        }
        return nil
    }

    // Native meeting apps: try fast Menu Bar first (Zoom, FaceTime, Webex), then Window AX tree (Teams, Slack, Discord)
    if !isBrowser {
        if let m = findMenuBarMuteControl(appEl: appEl) {
            return m
        }
    }
    return findWindowMuteControl(
        appEl: appEl,
        isBrowser: isBrowser,
        confirmedMeetingTitles: confirmedMeetingTitles
    )
}

private func matchBrowserAppByHelperCommand(
    commandLower: String,
    browsers: [NSRunningApplication]
) -> NSRunningApplication? {
    let rules: [(token: String, prefixes: [String])] = [
        ("microsoft edge", ["com.microsoft.edgemac"]),
        ("edgemac", ["com.microsoft.edgemac"]),
        ("google chrome", ["com.google.chrome"]),
        ("brave browser", ["com.brave.browser"]),
        ("vivaldi", ["com.vivaldi.vivaldi"]),
        ("opera", ["com.operasoftware.opera"]),
        ("librewolf", ["org.mozilla.librewolf"]),
        ("firefox", ["org.mozilla.firefox"]),
        ("plugin-container", ["org.mozilla.firefox", "org.mozilla.librewolf", "app.zen-browser.zen"]),
        ("zen", ["app.zen-browser.zen"]),
        ("arc", ["company.thebrowser.browser"]),
        ("dia", ["company.thebrowser.dia"]),
        ("orion", ["com.kagi.kagimacos"]),
        ("chromium", ["org.chromium.chromium"])
    ]
    for rule in rules {
        if commandLower.contains(rule.token) {
            if let hit = browsers.first(where: { app in
                let bid = (app.bundleIdentifier ?? "").lowercased()
                return rule.prefixes.contains { bid.hasPrefix($0) }
            }) {
                return hit
            }
        }
    }
    return nil
}

private func resolveMeetingCandidateApps() -> (apps: [NSRunningApplication], browserMeetingHints: [Int32: [String]]) {
    let running = NSWorkspace.shared.runningApplications.filter {
        !$0.isTerminated && $0.activationPolicy == .regular
    }
    let runningBrowsers = running.filter { isBrowserBundle($0.bundleIdentifier ?? "") }
    var pidMap: [Int32: (String, String)] = [:]
    for app in running {
        pidMap[app.processIdentifier] = (app.bundleIdentifier ?? "", app.localizedName ?? "")
    }

    var seenPids: Set<Int32> = []
    var nativeMicApps: [NSRunningApplication] = []
    var browserMicApps: [NSRunningApplication] = []
    var browserMeetingHints: [Int32: [String]] = [:]

    if let activeMics = activeExternalMicProcesses(pidMap: pidMap) {
        for proc in activeMics {
            var matchedApp: NSRunningApplication? = running.first { $0.processIdentifier == proc.pid }
            if matchedApp == nil && !proc.command.isEmpty {
                matchedApp = running.first { app in
                    guard let bundlePath = app.bundleURL?.path, !bundlePath.isEmpty else { return false }
                    return proc.command.hasPrefix(bundlePath + "/") || proc.command == bundlePath
                }
            }
            if matchedApp == nil {
                let cLow = proc.command.lowercased()
                if cLow.contains("avconferenced") {
                    matchedApp = running.first { ($0.bundleIdentifier ?? "").lowercased() == "com.apple.facetime" }
                } else if cLow.contains("webkit") {
                    matchedApp = running.first { ($0.bundleIdentifier ?? "").lowercased().hasPrefix("com.apple.safari") }
                } else {
                    matchedApp = matchBrowserAppByHelperCommand(commandLower: cLow, browsers: runningBrowsers)
                }
            }
            if let app = matchedApp, seenPids.insert(app.processIdentifier).inserted {
                let bid = app.bundleIdentifier ?? ""
                if isNativeMeetingBundle(bid) {
                    nativeMicApps.append(app)
                } else if isBrowserBundle(bid) {
                    browserMicApps.append(app)
                }
            }
        }
    }

    // Also include running dedicated native meeting apps (Zoom, Teams, FaceTime, Webex, etc.)
    // in case macOS 13 fallback is active or audio stream is hosted in a detached daemon.
    var fallbackNativeApps: [NSRunningApplication] = []
    for app in running {
        let bid = app.bundleIdentifier ?? ""
        if isNativeMeetingBundle(bid) && seenPids.insert(app.processIdentifier).inserted {
            fallbackNativeApps.append(app)
        }
    }

    // Fallback Pass 1 (0ms, no AppleScript): inspect window titles (and AXURL for Gecko browsers) on remaining browsers
    var fallbackBrowserApps: [NSRunningApplication] = []
    for app in runningBrowsers {
        let pid = app.processIdentifier
        if seenPids.contains(pid) { continue }
        let appEl = AXUIElementCreateApplication(pid)
        let wins = axElementArray(appEl, "AXWindows")
        var matched = false
        for win in wins.prefix(6) {
            let winTitle = axStringAttr(win, kAXTitleAttribute) ?? ""
            if isMeetingBrowserWindowTitle(winTitle) {
                matched = true
                browserMeetingHints[pid, default: []].append(winTitle)
                break
            }
        }
        if !matched {
            let bidLower = (app.bundleIdentifier ?? "").lowercased()
            if bidLower.contains("firefox") || bidLower.contains("librewolf") || bidLower.contains("zen") {
                if let firstWin = wins.first {
                    let areas = collectWebAreas(in: firstWin)
                    if areas.contains(where: { axStringAttr($0, "AXURL").map(isMeetingURL) ?? false }) {
                        matched = true
                    }
                }
            }
        }
        if matched && seenPids.insert(pid).inserted {
            fallbackBrowserApps.append(app)
        }
    }

    // Fallback Pass 2 (only when neither mic-active browsers nor window-title fallbacks matched):
    // inspect active Chromium/Safari browser tab URLs via fast AppleScript to catch Teams/Meet tabs with custom meeting names.
    if browserMicApps.isEmpty && fallbackBrowserApps.isEmpty && !runningBrowsers.isEmpty {
        let remainingBundleSet = Set(
            runningBrowsers
                .filter { !seenPids.contains($0.processIdentifier) }
                .compactMap { $0.bundleIdentifier?.lowercased() }
        )
        if !remainingBundleSet.isEmpty {
            let activeTabs = findActiveBrowserMeetingTabs(onlyBundles: remainingBundleSet)
            for tab in activeTabs {
                let tabBundleLower = tab.bundleID.lowercased()
                if let app = runningBrowsers.first(where: { ($0.bundleIdentifier ?? "").lowercased() == tabBundleLower }) {
                    let pid = app.processIdentifier
                    if !tab.tabTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        browserMeetingHints[pid, default: []].append(tab.tabTitle)
                    }
                    if seenPids.insert(pid).inserted {
                        fallbackBrowserApps.append(app)
                    }
                }
            }
        }
    }

    return (
        apps: nativeMicApps + browserMicApps + fallbackNativeApps + fallbackBrowserApps,
        browserMeetingHints: browserMeetingHints
    )
}

func handleMeetingMute() {
    guard isAccessibilityGranted() else {
        let payload: [String: Any] = [
            "changed": false,
            "already_muted": false,
            "pid": 0,
            "app": "",
            "method": "no_accessibility"
        ]
        JSONOut.emit(payload)
        return
    }

    let resolved = resolveMeetingCandidateApps()
    var firstAlreadyMuted: (Int32, String, String)? = nil

    for app in resolved.apps {
        let pid = app.processIdentifier
        let bid = app.bundleIdentifier ?? ""
        let name = app.localizedName ?? bid
        let hints = resolved.browserMeetingHints[pid] ?? []
        guard let match = findMeetingMuteControl(
            pid: pid,
            bundleID: bid,
            confirmedMeetingTitles: hints
        ) else {
            continue
        }
        switch match.state {
        case .currentlyUnmuted:
            let err = AXUIElementPerformAction(match.element, "AXPress" as CFString)
            if err == .success {
                let payload: [String: Any] = [
                    "changed": true,
                    "already_muted": false,
                    "pid": Int(pid),
                    "app": name,
                    "method": match.method
                ]
                JSONOut.emit(payload)
                return
            }
        case .currentlyMuted:
            // Strictly NEVER click an already-muted control!
            if firstAlreadyMuted == nil {
                firstAlreadyMuted = (pid, name, match.method)
            }
        }
    }

    if let already = firstAlreadyMuted {
        let payload: [String: Any] = [
            "changed": false,
            "already_muted": true,
            "pid": Int(already.0),
            "app": already.1,
            "method": already.2
        ]
        JSONOut.emit(payload)
    } else {
        let payload: [String: Any] = [
            "changed": false,
            "already_muted": false,
            "pid": 0,
            "app": "",
            "method": "none"
        ]
        JSONOut.emit(payload)
    }
}

func handleMeetingUnmute(pidArg: Int32, appName: String, method: String) {
    guard isAccessibilityGranted() else {
        let payload: [String: Any] = [
            "changed": false,
            "pid": Int(pidArg),
            "app": appName,
            "method": "no_accessibility"
        ]
        JSONOut.emit(payload)
        return
    }

    let running = NSWorkspace.shared.runningApplications.filter { !$0.isTerminated }
    var targetApp = running.first { $0.processIdentifier == pidArg }
    if targetApp == nil && !appName.isEmpty {
        targetApp = running.first { ($0.localizedName ?? "").lowercased() == appName.lowercased() }
    }
    guard let app = targetApp else {
        let payload: [String: Any] = [
            "changed": false,
            "pid": Int(pidArg),
            "app": appName,
            "method": method
        ]
        JSONOut.emit(payload)
        return
    }

    let pid = app.processIdentifier
    let bid = app.bundleIdentifier ?? ""
    let pref = method.isEmpty ? nil : method
    guard let match = findMeetingMuteControl(pid: pid, bundleID: bid, preferredMethod: pref) else {
        let payload: [String: Any] = [
            "changed": false,
            "pid": Int(pid),
            "app": app.localizedName ?? appName,
            "method": method
        ]
        JSONOut.emit(payload)
        return
    }

    // Only press if the meeting control is STILL muted (never accidentally re-mute if user unmuted manually!)
    if match.state == .currentlyMuted {
        let err = AXUIElementPerformAction(match.element, "AXPress" as CFString)
        let payload: [String: Any] = [
            "changed": err == .success,
            "pid": Int(pid),
            "app": app.localizedName ?? appName,
            "method": match.method
        ]
        JSONOut.emit(payload)
    } else {
        let payload: [String: Any] = [
            "changed": false,
            "pid": Int(pid),
            "app": app.localizedName ?? appName,
            "method": match.method
        ]
        JSONOut.emit(payload)
    }
}

// Entrypoint CLI Router
let args = CommandLine.arguments
let cmd = args.count > 1 ? args[1] : "permissions"

func argValue(_ flag: String, defaultVal: String = "") -> String {
    if let idx = args.firstIndex(of: flag), idx + 1 < args.count {
        return args[idx + 1]
    }
    return defaultVal
}

switch cmd {
case "permissions":
    handlePermissions()
case "open-settings":
    handleOpenSettings(args.count > 2 ? args[2] : "screen")
case "request-permission":
    handleRequestPermission(args.count > 2 ? args[2] : "screen")
case "active-window":
    handleActiveWindow()
case "observe-dictation-context":
    let rawPid = Int32(argValue("--pid", defaultVal: "0")) ?? 0
    handleObserveDictationContext(targetPid: rawPid > 0 ? rawPid : nil)
case "read-focused-text":
    let expectedPid = Int32(argValue("--pid", defaultVal: "0")) ?? 0
    handleReadFocusedText(expectedPid: expectedPid)
case "read-selection":
    handleReadSelection(expectedPid: Int32(argValue("--pid", defaultVal: "0")) ?? 0)
case "audio-env":
    handleAudioEnvironment()
case "capture-window-ocr":
    let includeImg = args.contains("--image")
    let meetingMode = args.contains("--meeting")
    let allowFallback = args.contains("--allow-fallback")
    let prefApp = argValue("--preferred-app", defaultVal: "")
    let rawCustomWords = argValue("--custom-words", defaultVal: "")
    let customWords = rawCustomWords
        .split(separator: ",")
        .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        .filter { $0.count >= 2 }
    let rawLastDhash = argValue("--last-dhash", defaultVal: "").trimmingCharacters(in: .whitespacesAndNewlines)
    let lastDhash: UInt64? = rawLastDhash.isEmpty ? nil : UInt64(rawLastDhash, radix: 16)
    handleCaptureWindowOCR(
        includeImage: includeImg,
        meetingMode: meetingMode,
        preferredApp: prefApp.isEmpty ? nil : prefApp,
        allowFallback: allowFallback,
        customWords: customWords,
        lastDhash: lastDhash
    )
case "share-state":
    handleShareState()
case "clipboard":
    handleClipboard()
case "calendar":
    handleCalendar()
case "record-dual-audio":
    let outDir = args.count > 2 ? args[2] : secureTempDir("backtext-audio").path
    let secs = args.count > 3 ? (Double(args[3]) ?? 8.0) : 8.0
    handleRecordDualAudio(outDir: outDir, seconds: secs)
case "stream-dual-audio":
    let outDir = args.count > 2 ? args[2] : secureTempDir("backtext-audio").path
    let secs = args.count > 3 ? (Double(args[3]) ?? 4.5) : 4.5
    handleStreamDualAudio(outDir: outDir, chunkSecs: secs)
case "record-dictation":
    let outWav = args.count > 2 ? args[2] : secureTempFilePath("backtext-dictation.wav")
    handleRecordDictation(outPath: outWav)
case "probe-call-audio":
    if #available(macOS 14.2, *) {
        handleProbeCallAudio(seconds: args.count > 2 ? (Double(args[2]) ?? 5.0) : 5.0)
    }
case "self-test-mic-downmix":
    handleSelfTestMicDownmix()
case "dictation-daemon":
    handleDictationDaemon()
case "clipboard-guard":
    handleClipboardGuard()
case "paste-text":
    handlePasteText()
case "record-mic":
    let outWav = args.count > 2 ? args[2] : secureTempFilePath("backtext-self.wav")
    let secs = args.count > 3 ? (Double(args[3]) ?? 6.0) : 6.0
    handleRecordMic(outPath: outWav, seconds: secs)
case "convert-media":
    handleConvertMedia(inPath: argValue("--in"), outPath: argValue("--out"))
case "audio-duck":
    handleAudioDuck(mode: argValue("--mode", defaultVal: "duck"))
case "audio-restore":
    let devId = UInt32(argValue("--device-id", defaultVal: "0")) ?? 0
    let vol = Float32(argValue("--volume", defaultVal: "0.5")) ?? 0.5
    let muted = argValue("--muted", defaultVal: "false").lowercased() == "true"
    let mode = argValue("--mode", defaultVal: "duck")
    handleAudioRestore(deviceIdArg: devId, prevVolume: vol, prevMuted: muted, mode: mode)
case "meeting-mute":
    handleMeetingMute()
case "meeting-unmute":
    let pid = Int32(argValue("--pid", defaultVal: "0")) ?? 0
    let appName = argValue("--app", defaultVal: "")
    let method = argValue("--method", defaultVal: "")
    handleMeetingUnmute(pidArg: pid, appName: appName, method: method)
case "watch-hotkey":
    handleWatchHotkey(
        hoverSpec: argValue("--hover", defaultVal: "none"),
        voiceSpec: argValue("--voice", defaultVal: "none"),
        voiceContextSpec: argValue("--voice-context", defaultVal: "none"),
        voiceMode: argValue("--voice-mode", defaultVal: "toggle"),
        watchEscape: args.contains("--watch-escape")
    )
default:
    JSONOut.emit(["error": "Unknown subcommand: \(cmd)"])
}
