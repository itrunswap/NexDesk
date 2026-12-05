import Cocoa
import CoreVideo
import FlutterMacOS
import ServiceManagement

class MainFlutterWindow: NSWindow {
  private var remoteTexture: RemoteTextureChannel?
  private var background: NexDeskBackground?
  private var sessions: SessionWindows?

  override func awakeFromNib() {
    let flutterViewController = FlutterViewController()
    let windowFrame = self.frame
    self.contentViewController = flutterViewController
    if let work = (screen ?? NSScreen.main)?.visibleFrame {
      let width = min(windowFrame.width, floor(work.width * 0.9))
      let height = min(windowFrame.height, floor(work.height * 0.9))
      setFrame(NSRect(x: work.midX - width / 2, y: work.midY - height / 2,
                      width: width, height: height), display: true)
    } else {
      setFrame(windowFrame, display: true)
    }
    self.tabbingMode = .disallowed

    RegisterGeneratedPlugins(registry: flutterViewController)
    remoteTexture = RemoteTextureChannel(flutterViewController.registrar(forPlugin: "NexDeskTexture"), window: self)
    let messenger = flutterViewController.engine.binaryMessenger
    let sessions = SessionWindows(messenger: messenger, homeWindow: self)
    self.sessions = sessions
    background = NexDeskBackground(
      window: self, messenger: messenger,
      hasSessions: { [weak sessions] in sessions?.hasWindows == true },
      dropFiles: { [weak self] urls in self?.remoteTexture?.drop(urls) ?? false })

    super.awakeFromNib()
  }
}

private final class SessionWindows {
  private let channel: FlutterMethodChannel
  private weak var homeWindow: NSWindow?
  private var windows: [Int64: SessionFlutterWindow] = [:]

  var hasWindows: Bool { !windows.isEmpty }

  init(messenger: FlutterBinaryMessenger, homeWindow: NSWindow) {
    self.homeWindow = homeWindow
    channel = FlutterMethodChannel(name: "dev.nexdesk/session_window", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, reply in
      guard let self else { reply(false); return }
      switch call.method {
      case "open":
        guard let values = call.arguments as? [String: Any],
              let id = (values["id"] as? NSNumber)?.int64Value, id > 0,
              let title = values["title"] as? String, !title.isEmpty, title.utf8.count <= 1024,
              let launch = values["launch"] as? String, !launch.isEmpty, launch.utf8.count <= 16384,
              self.windows[id] == nil else { reply(false); return }
        let window = SessionFlutterWindow(title: title, launch: launch, screen: self.homeWindow?.screen, homeChannel: self.channel) { [weak self] in
          guard let self else { return }
          self.windows.removeValue(forKey: id)
          self.channel.invokeMethod("closed", arguments: id)
        }
        self.windows[id] = window
        window.show()
        reply(true)
      case "focus", "requestClose":
        guard let id = (call.arguments as? NSNumber)?.int64Value,
              let window = self.windows[id] else { reply(false); return }
        window.show()
        if call.method == "requestClose" { window.requestClose() }
        reply(true)
      default:
        reply(FlutterMethodNotImplemented)
      }
    }
  }

  deinit { channel.setMethodCallHandler(nil) }
}

private final class SessionFlutterWindow: NSObject, NSWindowDelegate, NSDraggingDestination {
  private let window: NSWindow
  private let channel: FlutterMethodChannel
  private var remoteTexture: RemoteTextureChannel?
  private let onClosed: () -> Void

  init(title: String, launch: String, screen: NSScreen?, homeChannel: FlutterMethodChannel, onClosed: @escaping () -> Void) {
    let project = FlutterDartProject()
    project.dartEntrypointArguments = ["--nexdesk-session-window", launch]
    let controller = FlutterViewController(project: project)
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1060, height: 720),
      styleMask: [.titled, .closable, .miniaturizable, .resizable],
      backing: .buffered, defer: false)
    self.window = window
    self.onClosed = onClosed
    channel = FlutterMethodChannel(name: "dev.nexdesk/session_window", binaryMessenger: controller.engine.binaryMessenger)
    super.init()
    window.title = title
    window.tabbingMode = .disallowed
    window.isReleasedWhenClosed = false
    configureSessionContent(window, controller: controller, visibleFrame: (screen ?? NSScreen.main)?.visibleFrame)
    window.delegate = self
    RegisterGeneratedPlugins(registry: controller)
    remoteTexture = RemoteTextureChannel(controller.registrar(forPlugin: "NexDeskTexture"), window: window)
    channel.setMethodCallHandler { [weak self] call, reply in
      if call.method == "displayPreferences" {
        homeChannel.invokeMethod("displayPreferences", arguments: call.arguments, result: reply)
        return
      }
      if call.method == "minimize" {
        self?.window.miniaturize(nil)
        reply(self != nil)
        return
      }
      if call.method == "fitFrame" {
        guard let window = self?.window, let screen = window.screen,
              !window.styleMask.contains(.fullScreen),
              let dims = call.arguments as? [Int], dims.count == 2,
              dims.allSatisfy({ (1...8192).contains($0) }) else { reply(false); return }
        let work = screen.visibleFrame
        let area = window.contentRect(forFrameRect: work)
        let w = CGFloat(dims[0]) / window.backingScaleFactor
        let h = CGFloat(dims[1]) / window.backingScaleFactor
        let factor = min(1, area.width / w, area.height / h)
        let size = NSSize(width: ceil(w * factor), height: ceil(h * factor))
        var frame = window.frameRect(forContentRect: NSRect(origin: .zero, size: size))
        frame.origin.x = max(work.minX, min(window.frame.minX, work.maxX - frame.width))
        frame.origin.y = max(work.minY, min(window.frame.maxY - frame.height, work.maxY - frame.height))
        window.setFrame(frame, display: true)
        reply(true)
        return
      }
      guard call.method == "close" else { reply(FlutterMethodNotImplemented); return }
      reply(true)
      DispatchQueue.main.async { [weak self] in self?.window.close() }
    }
  }

  func show() {
    if window.isMiniaturized { window.deminiaturize(nil) }
    window.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
  }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    channel.invokeMethod("requestClose", arguments: nil)
    return false
  }

  func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
    sender.draggingSourceOperationMask.contains(.copy) ? .copy : []
  }

  func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    let urls = sender.draggingPasteboard.readObjects(
      forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    return remoteTexture?.drop(urls) ?? false
  }

  func requestClose() { window.performClose(nil) }

  func windowWillClose(_ notification: Notification) {
    channel.setMethodCallHandler(nil)
    window.unregisterDraggedTypes()
    remoteTexture = nil
    onClosed()
  }
}

private final class NexDeskBackground: NSObject, NSWindowDelegate, NSDraggingDestination {
  private weak var window: NSWindow?
  private let channel: FlutterMethodChannel
  private var item: NSStatusItem?
  private let hasSessions: () -> Bool
  private let dropFiles: ([URL]) -> Bool

  init(window: NSWindow, messenger: FlutterBinaryMessenger,
       hasSessions: @escaping () -> Bool, dropFiles: @escaping ([URL]) -> Bool) {
    self.window = window
    self.hasSessions = hasSessions
    self.dropFiles = dropFiles
    self.channel = FlutterMethodChannel(name: "dev.nexdesk/background", binaryMessenger: messenger)
    super.init()
    window.delegate = self
    configureTray(UserDefaults.standard.bool(forKey: "nexdesk.tray"))
    channel.setMethodCallHandler { [weak self] call, reply in
      guard let self = self else {
        reply(FlutterMethodNotImplemented)
        return
      }
      switch call.method {
      case "appVersion":
        reply(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)
      case "status":
        var supported = false
        var enabled = false
        if #available(macOS 13.0, *) {
          supported = true
          enabled = SMAppService.mainApp.status == .enabled
        }
        reply([
          "traySupported": true, "trayEnabled": self.item != nil,
          "startupSupported": supported, "startupEnabled": enabled,
        ])
      case "setTray":
        guard let enabled = call.arguments as? Bool else {
          reply(FlutterError(code: "argument", message: nil, details: nil))
          return
        }
        self.configureTray(enabled)
        UserDefaults.standard.set(enabled, forKey: "nexdesk.tray")
        reply(nil)
      case "setStartup":
        guard let enabled = call.arguments as? Bool, #available(macOS 13.0, *) else {
          reply(FlutterError(code: "unavailable", message: nil, details: nil))
          return
        }
        do {
          let service = SMAppService.mainApp
          if enabled && service.status != .enabled {
            try service.register()
            if service.status == .requiresApproval {
              SMAppService.openSystemSettingsLoginItems()
            }
          } else if !enabled && service.status != .notRegistered {
            try service.unregister()
          }
          reply(nil)
        } catch {
          reply(FlutterError(code: "startup", message: nil, details: nil))
        }
      default:
        reply(FlutterMethodNotImplemented)
      }
    }
  }

  func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
    sender.draggingSourceOperationMask.contains(.copy) ? .copy : []
  }

  func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    let urls = sender.draggingPasteboard.readObjects(
      forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    return dropFiles(urls)
  }

  private func configureTray(_ enabled: Bool) {
    if !enabled {
      if let item = item { NSStatusBar.system.removeStatusItem(item) }
      item = nil
      return
    }
    guard item == nil else { return }
    let status = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    if let mark = NSApp.applicationIconImage.copy() as? NSImage {
      mark.size = NSSize(width: 17, height: 17)
      status.button?.image = mark
    } else {
      status.button?.title = "Twinsill"
    }
    status.button?.toolTip = "邻窗 Twinsill"
    let menu = NSMenu()
    let open = menu.addItem(withTitle: "打开邻窗 Twinsill", action: #selector(showWindow), keyEquivalent: "")
    open.target = self
    let exit = menu.addItem(withTitle: "退出邻窗 Twinsill", action: #selector(exitApp), keyEquivalent: "q")
    exit.target = self
    status.menu = menu
    item = status
  }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    if item != nil {
      sender.orderOut(nil)
      return false
    }
    if hasSessions() {
      sender.miniaturize(nil)
      return false
    }
    return true
  }

  @objc private func showWindow() {
    window?.makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
  }

  @objc private func exitApp() { NSApp.terminate(nil) }

  deinit {
    channel.setMethodCallHandler(nil)
    if let item = item { NSStatusBar.system.removeStatusItem(item) }
  }
}

private final class FrameLibrary {
  typealias FrameCallback = @convention(c) (UInt64, UnsafeMutableRawPointer?) -> Void
  typealias SetCallback = @convention(c) (UInt64, FrameCallback?, UnsafeMutableRawPointer?) -> Void
  typealias Sequence = @convention(c) (UInt64) -> UInt64
  typealias CopyBGRA = @convention(c) (UInt64, UInt32, UInt32, UnsafeMutableRawPointer, UInt32, Int) -> Bool
  typealias AcquireCV = @convention(c) (UInt64, UnsafeMutablePointer<UnsafeMutableRawPointer?>,
    UnsafeMutablePointer<UInt64>, UnsafeMutablePointer<Int32>, UnsafeMutablePointer<UInt32>) -> UnsafeRawPointer?
  typealias Release = @convention(c) (UnsafeRawPointer) -> Void
  typealias ReportRender = @convention(c) (UInt64, UnsafeRawPointer, UInt64, UInt32) -> Void

  let handle: UnsafeMutableRawPointer
  let sequence: Sequence
  let dimensions: Sequence
  let setCallback: SetCallback?
  let copyBGRA: CopyBGRA
  let acquireCV: AcquireCV?
  let release: Release?
  let reportRender: ReportRender?

  init?(_ path: String) {
    guard path.hasPrefix("/"), URL(fileURLWithPath: path).lastPathComponent == "libnexdesk_ffi.dylib",
          let library = dlopen(path, RTLD_NOW | RTLD_LOCAL) else { return nil }
    guard let sequence = dlsym(library, "nexdesk_m1_frame_sequence"),
          let dimensions = dlsym(library, "nexdesk_m1_frame_size"),
          let copyBGRA = dlsym(library, "nexdesk_m1_copy_bgra") else {
      dlclose(library)
      return nil
    }
    handle = library
    self.sequence = unsafeBitCast(sequence, to: Sequence.self)
    self.dimensions = unsafeBitCast(dimensions, to: Sequence.self)
    setCallback = dlsym(library, "nexdesk_m1_set_frame_callback").map {
      unsafeBitCast($0, to: SetCallback.self)
    }
    self.copyBGRA = unsafeBitCast(copyBGRA, to: CopyBGRA.self)
    acquireCV = dlsym(library, "nexdesk_m1_acquire_cv_render_frame").map {
      unsafeBitCast($0, to: AcquireCV.self)
    }
    release = dlsym(library, "nexdesk_m1_release_frame").map {
      unsafeBitCast($0, to: Release.self)
    }
    reportRender = dlsym(library, "nexdesk_m1_report_gpu_render").map {
      unsafeBitCast($0, to: ReportRender.self)
    }
  }

  deinit { dlclose(handle) }
}

private final class RemoteTexture: NSObject, FlutterTexture {
  let backend: FrameLibrary
  let viewer: UInt64
  private let worker = DispatchQueue(label: "dev.nexdesk.video.presentation", qos: .userInitiated)
  private let sourcePool = VideoBufferPool()
  private let renderer = MacVideoRenderer()
  private lazy var nativeRenderer = MacNativeVideoRenderer()  // Presentation worker only.
  private let lock = NSLock()
  private var latest: CVPixelBuffer?
  private var wakeQueued = false  // Protected by lock on the producer and main threads.
  var onWake: (() -> Void)?        // Main thread only.
  // Accessed on the main thread. The raster thread only reads latest under lock.
  private var busy = false
  private var needsAdvance = false
  private var attached = true
  private var delivered: UInt64 = 0
  private var settings = VideoPresentation.standard
  private var accelerated: Bool

  init(_ backend: FrameLibrary, _ viewer: UInt64, accelerated: Bool) {
    self.backend = backend
    self.viewer = viewer
    self.accelerated = accelerated
  }

  func copyPixelBuffer() -> Unmanaged<CVPixelBuffer>? {
    lock.lock()
    defer { lock.unlock() }
    return latest.map { Unmanaged.passRetained($0) }
  }

  func configure(_ next: VideoPresentation) {
    if settings != next {
      settings = next
      delivered = 0
    }
  }

  func setAcceleration(_ enabled: Bool) -> Bool {
    if enabled && backend.acquireCV == nil { return false }
    if accelerated != enabled {
      accelerated = enabled
      delivered = 0
    }
    return true
  }

  func enqueueWake() {
    lock.lock()
    if wakeQueued { lock.unlock(); return }
    wakeQueued = true
    lock.unlock()
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.lock.lock()
      self.wakeQueued = false
      self.lock.unlock()
      self.onWake?()
    }
  }

  func detach() {
    backend.setCallback?(viewer, nil, nil)
    attached = false
    onWake = nil
    needsAdvance = false
  }

  func advance(onFrame: @escaping () -> Void) {
    guard attached else { return }
    if busy { needsAdvance = true; return }
    let sequence = backend.sequence(viewer)
    guard sequence > 0, sequence != delivered else { return }
    let requested = settings
    let useGPU = accelerated
    busy = true
    worker.async { [self] in
      let rendered = autoreleasepool {
        present(sequence: sequence, settings: requested, accelerated: useGPU)
      }
      DispatchQueue.main.async { [self] in
        busy = false
        guard attached else { return }
        if requested == settings, useGPU == accelerated, let (frame, revision) = rendered {
          lock.lock()
          latest = frame
          lock.unlock()
          delivered = revision
          onFrame()
        }
        if needsAdvance {
          needsAdvance = false
          advance(onFrame: onFrame)
        }
      }
    }
  }

  private func present(sequence: UInt64, settings: VideoPresentation,
                       accelerated: Bool) -> (CVPixelBuffer, UInt64)? {
    if accelerated, let rendered = presentNative(settings) { return rendered }
    guard let original = readFrame(),
          let pixels = renderer.present(original, as: settings, accelerated: accelerated)
    else { return nil }
    return (pixels, sequence)
  }

  private func presentNative(_ settings: VideoPresentation) -> (CVPixelBuffer, UInt64)? {
    guard let acquire = backend.acquireCV, let release = backend.release,
          let report = backend.reportRender, nativeRenderer.available else { return nil }
    var image: UnsafeMutableRawPointer?
    var sequence: UInt64 = 0
    var color: Int32 = 0
    var sharpness: UInt32 = 100
    guard let lease = acquire(viewer, &image, &sequence, &color, &sharpness) else { return nil }
    defer { release(lease) }
    guard let image else { return nil }
    let source = Unmanaged<CVPixelBuffer>.fromOpaque(image).takeRetainedValue()
    guard let (pixels, renderUS) = nativeRenderer.present(source, color: color, sharpness: sharpness,
                                                          as: settings) else { return nil }
    report(viewer, lease, sequence, renderUS)
    return (pixels, sequence)
  }

  private func readFrame() -> CVPixelBuffer? {
    let dimensions = backend.dimensions(viewer)
    let width = UInt32(dimensions >> 32)
    let height = UInt32(truncatingIfNeeded: dimensions)
    guard width > 0, height > 0, width <= 4096, height <= 4096 else { return nil }
    guard let image = sourcePool.buffer(width: Int(width), height: Int(height)),
          CVPixelBufferLockBaseAddress(image, []) == kCVReturnSuccess else { return nil }
    defer { CVPixelBufferUnlockBaseAddress(image, []) }
    guard let destination = CVPixelBufferGetBaseAddress(image) else { return nil }
    let stride = CVPixelBufferGetBytesPerRow(image)
    guard backend.copyBGRA(viewer, width, height, destination, UInt32(stride), stride * Int(height))
    else { return nil }
    return image
  }
}

private final class RemoteTextureChannel {
  private struct Registration {
    let id: Int64
    let texture: RemoteTexture
  }

  private let registry: FlutterTextureRegistry
  private let channel: FlutterMethodChannel
  private var textures: [UInt64: Registration] = [:]
  private var timer: Timer?
  private weak var window: NSWindow?
  private var acceptsDrops = false

  init(_ registrar: FlutterPluginRegistrar, window: NSWindow) {
    self.window = window
    registry = registrar.textures
    channel = FlutterMethodChannel(name: "dev.nexdesk/m1_texture", binaryMessenger: registrar.messenger)
    channel.setMethodCallHandler { [weak self] call, result in self?.handle(call, result) }
  }

  deinit {
    channel.setMethodCallHandler(nil)
    timer?.invalidate()
    for registration in textures.values {
      registration.texture.detach()
      registry.unregisterTexture(registration.id)
    }
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    if call.method == "fullscreen" {
      guard let target = call.arguments as? Bool, let window else {
        result(FlutterError(code: "window_mode_unavailable", message: nil, details: nil))
        return
      }
      if window.styleMask.contains(.fullScreen) != target { window.toggleFullScreen(nil) }
      result(nil)
    } else if call.method == "acceptFileDrops" {
      acceptsDrops = call.arguments as? Bool == true
      if acceptsDrops { window?.registerForDraggedTypes([.fileURL]) }
      else { window?.unregisterDraggedTypes() }
      result(nil)
    } else if call.method == "selectDirectory" || call.method == "selectFiles" {
      guard let window else { result(nil); return }
      let folders = call.method == "selectDirectory"
      let panel = NSOpenPanel()
      panel.canChooseFiles = !folders
      panel.canChooseDirectories = folders
      panel.allowsMultipleSelection = !folders
      panel.beginSheetModal(for: window) { response in
        guard response == .OK else { result(nil); return }
        if folders { result(panel.url?.path) }
        else { result(panel.urls.prefix(33).map(\.path)) }
      }
    } else if call.method == "presentation" {
      guard let args = call.arguments as? [String: Any],
            let id = args["texture"] as? NSNumber,
            let registration = textures.values.first(where: { $0.id == id.int64Value }),
            let sw = args["sourceWidth"] as? Int, let sh = args["sourceHeight"] as? Int,
            let tw = args["targetWidth"] as? Int, let th = args["targetHeight"] as? Int,
            let shadows = args["liftShadows"] as? Bool,
            [sw, sh, tw, th].allSatisfy({ (0...4096).contains($0) }) else { result(false); return }
      let settings = VideoPresentation(sourceWidth: sw, sourceHeight: sh, targetWidth: tw,
                                       targetHeight: th, liftShadows: shadows)
      registration.texture.configure(settings)
      advance(registration)
      result(true)
    } else if call.method == "renderAcceleration" {
      guard let args = call.arguments as? [String: Any], let viewer = args["viewer"] as? NSNumber,
            let registration = textures[viewer.uint64Value], let enabled = args["accelerated"] as? Bool,
            registration.texture.setAcceleration(enabled) else { result(nil); return }
      advance(registration)
      result(registration.id)
    } else if call.method == "detach" {
      if let viewer = call.arguments as? NSNumber,
         let registration = textures.removeValue(forKey: viewer.uint64Value) {
        registration.texture.detach()
        registry.unregisterTexture(registration.id)
        if !textures.values.contains(where: { $0.texture.backend.setCallback == nil }) {
          timer?.invalidate()
          timer = nil
        }
      }
      result(nil)
    } else if call.method == "attach" {
      guard let args = call.arguments as? [String: Any], let viewer = args["viewer"] as? NSNumber,
            viewer.int64Value > 0, let library = args["library"] as? String else {
        result(FlutterError(code: "native_library_unavailable", message: nil, details: nil))
        return
      }
      if let existing = textures[viewer.uint64Value] { result(existing.id); return }
      guard textures.count < 16 else {
        result(FlutterError(code: "texture_limit", message: nil, details: nil))
        return
      }
      guard let backend = FrameLibrary(library) else {
        result(FlutterError(code: "native_library_unavailable", message: nil, details: nil))
        return
      }
      let source = RemoteTexture(backend, viewer.uint64Value, accelerated: args["accelerated"] as? Bool ?? true)
      let id = registry.register(source)
      guard id != 0 else {
        result(FlutterError(code: "texture_registration_failed", message: nil, details: nil))
        return
      }
      textures[viewer.uint64Value] = Registration(id: id, texture: source)
      if let setCallback = backend.setCallback {
        source.onWake = { [weak self, weak source] in
          guard let self, let source, let registration = self.textures[source.viewer],
                registration.texture === source else { return }
          self.advance(registration)
        }
        setCallback(source.viewer, { _, context in
          guard let context else { return }
          Unmanaged<RemoteTexture>.fromOpaque(context).takeUnretainedValue().enqueueWake()
        }, Unmanaged.passUnretained(source).toOpaque())
        source.onWake?()
      } else if timer == nil {
        let clock = Timer(timeInterval: 0.016, repeats: true) { [weak self] _ in self?.advanceAll() }
        RunLoop.main.add(clock, forMode: .common)
        timer = clock
      }
      result(id)
    } else {
      result(FlutterMethodNotImplemented)
    }
  }

  func drop(_ urls: [URL]) -> Bool {
    guard acceptsDrops, !urls.isEmpty else { return false }
    channel.invokeMethod("filesDropped", arguments: urls.prefix(33).map(\.path))
    return true
  }

  private func advanceAll() {
    for registration in textures.values where registration.texture.backend.setCallback == nil {
      advance(registration)
    }
  }

  private func advance(_ registration: Registration) {
    let texture = registration.texture
    texture.advance { [weak self, weak texture] in
      guard let self, let texture,
            let current = self.textures[texture.viewer], current.texture === texture else { return }
      self.registry.textureFrameAvailable(current.id)
    }
  }
}
