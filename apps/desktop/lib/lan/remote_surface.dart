import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'native_desktop.dart';

enum SurfaceScale {
  fit('适配窗口'),
  original('原始像素（物理 1:1）'),
  enlarge('放大到 200%');

  const SurfaceScale(this.label);
  final String label;
}

typedef SurfaceGeometry = ({
  Size frame,
  Size viewport,
  Size drawn,
  double scale,
  double dpr,
  FilterQuality filter,
});

/// Sampled by diagnostics without rebuilding a texture on every video frame.
class SurfaceMeasurements {
  Object? _owner;
  SurfaceGeometry? latest;

  void record(Object owner, SurfaceGeometry geometry) {
    _owner = owner;
    latest = geometry;
  }

  void detach(Object owner) {
    if (identical(_owner, owner)) {
      latest = null;
      _owner = null;
    }
  }
}

({Size size, double physicalScale, FilterQuality filter}) remoteFrameLayout(
  Size viewport,
  Size frame,
  SurfaceScale scale,
  double pixelRatio, {
  int? zoomPercent,
}) {
  final fit = math.min(
    viewport.width * pixelRatio / frame.width,
    viewport.height * pixelRatio / frame.height,
  );
  final whole = fit.floor();
  // At most 1% margin per side avoids filtering small type for a few spare pixels.
  final factor = zoomPercent == null
      ? switch (scale) {
          SurfaceScale.fit when whole >= 1 && fit <= whole * 1.02 =>
            whole.toDouble(),
          SurfaceScale.fit => fit,
          SurfaceScale.original => 1.0,
          SurfaceScale.enlarge => 2.0,
        }
      : zoomPercent.clamp(100, 400) / 100;
  final filter = factor >= 1 && factor == factor.roundToDouble()
      ? FilterQuality.none
      : factor > 0.5
      ? FilterQuality.high
      : FilterQuality.medium;
  return (
    size: frame * (factor / pixelRatio),
    physicalScale: factor,
    filter: filter,
  );
}

typedef DesktopActionSender = bool Function(
  int viewer,
  DesktopAction action, {
  int generation,
  int x,
  int y,
  int code,
  bool down,
});

MouseCursor remoteCursor(int kind) {
  const shapes = [
    SystemMouseCursors.basic,
    SystemMouseCursors.text,
    SystemMouseCursors.click,
    SystemMouseCursors.wait,
    SystemMouseCursors.precise,
    SystemMouseCursors.resizeUpDown,
    SystemMouseCursors.resizeLeftRight,
    SystemMouseCursors.resizeUpLeftDownRight,
    SystemMouseCursors.resizeUpRightDownLeft,
    SystemMouseCursors.move,
    SystemMouseCursors.forbidden,
    SystemMouseCursors.none,
  ];
  return kind >= 0 && kind < shapes.length
      ? shapes[kind]
      : SystemMouseCursors.basic;
}

class RemoteSurface extends StatefulWidget {
  const RemoteSurface({
    super.key,
    required this.send,
    this.cursorChanges,
    required this.viewer,
    required this.texture,
    required this.focus,
    required this.frameWidth,
    required this.frameHeight,
    required this.generation,
    required this.canInput,
    this.scale = SurfaceScale.fit,
    this.zoomPercent,
    this.measurements,
    this.liftShadows = false,
    this.wheelSpeed = 100,
    this.invertWheel = false,
    this.swapButtons = false,
    this.forwardShortcuts = true,
    this.onShortcut,
    this.onSelectPreview,
    this.onOpenPreview,
  });

  final DesktopActionSender send;
  final Stream<int> Function(int viewer)? cursorChanges;
  final int viewer, texture, frameWidth, frameHeight, generation;
  final FocusNode focus;
  final bool canInput;
  final SurfaceScale scale;
  final int? zoomPercent;
  final SurfaceMeasurements? measurements;
  final bool liftShadows;
  final int wheelSpeed;
  final bool invertWheel, swapButtons, forwardShortcuts;
  final bool Function(KeyEvent)? onShortcut;
  final VoidCallback? onSelectPreview, onOpenPreview;

  @override
  State<RemoteSurface> createState() => _RemoteSurfaceState();
}

class _RemoteSurfaceState extends State<RemoteSurface>
    with WidgetsBindingObserver {
  final _motion = Stopwatch()..start();
  int _buttons = 0;
  int _lastMove = -100;
  Offset _wheelRemainder = Offset.zero;
  final _vertical = ScrollController();
  final _horizontal = ScrollController();
  StreamSubscription<int>? _cursorSubscription;
  MouseCursor _cursor = SystemMouseCursors.basic;
  bool get _usesRemoteCursor => widget.canInput && widget.onOpenPreview == null;

  void _listenCursor() {
    _cursorSubscription?.cancel();
    _cursor = SystemMouseCursors.basic;
    _cursorSubscription = widget.cursorChanges?.call(widget.viewer).listen((
      kind,
    ) {
      final cursor = remoteCursor(kind);
      if (!mounted || cursor == _cursor) return;
      if (_usesRemoteCursor) {
        setState(() => _cursor = cursor);
      } else {
        _cursor = cursor;
      }
    });
  }

  Timer? _pendingMove;
  (int, int)? _latestMove;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _listenCursor();
  }

  @override
  void didUpdateWidget(RemoteSurface old) {
    super.didUpdateWidget(old);
    if (old.viewer != widget.viewer ||
        old.cursorChanges != widget.cursorChanges) {
      _listenCursor();
    }
    if (old.measurements != widget.measurements) old.measurements?.detach(this);
    if (old.canInput && !widget.canInput ||
        old.generation != widget.generation ||
        old.scale != widget.scale ||
        old.zoomPercent != widget.zoomPercent ||
        old.viewer != widget.viewer) {
      if (old.viewer != widget.viewer) {
        old.send(old.viewer, DesktopAction.release);
      }
      _release();
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _release();
  }

  @override
  void dispose() {
    _release();
    widget.measurements?.detach(this);
    _cursorSubscription?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    _vertical.dispose();
    _horizontal.dispose();
    super.dispose();
  }

  void _release() {
    _cancelMove();
    _buttons = 0;
    _wheelRemainder = Offset.zero;
    widget.send(widget.viewer, DesktopAction.release);
  }

  void _cancelMove() {
    _pendingMove?.cancel();
    _pendingMove = null;
    _latestMove = null;
  }

  void _flushMove() {
    _pendingMove = null;
    final point = _latestMove;
    _latestMove = null;
    if (!mounted || !widget.canInput || point == null) return;
    _lastMove = _motion.elapsedMilliseconds;
    widget.send(
      widget.viewer,
      DesktopAction.move,
      generation: widget.generation,
      x: point.$1,
      y: point.$2,
    );
  }

  KeyEventResult _key(FocusNode _, KeyEvent event) {
    if (widget.onShortcut?.call(event) == true) return KeyEventResult.handled;
    if (!widget.canInput) return KeyEventResult.ignored;
    final usage = event.physicalKey.usbHidUsage;
    if (usage < 0x00070004 || usage > 0x000700e7) return KeyEventResult.ignored;
    if (!widget.forwardShortcuts) {
      final keyboard = HardwareKeyboard.instance;
      final systemKey = usage == 0x000700e3 || usage == 0x000700e7;
      final systemChord =
          keyboard.isMetaPressed ||
          keyboard.isAltPressed &&
              (usage == 0x0007002b || usage == 0x0007003d) ||
          keyboard.isControlPressed && usage == 0x00070029;
      if (systemKey || systemChord) {
        _release();
        return KeyEventResult.ignored;
      }
    }
    widget.send(
      widget.viewer,
      DesktopAction.key,
      generation: widget.generation,
      code: usage,
      down: event is! KeyUpEvent,
    );
    return KeyEventResult.handled;
  }

  (int, int) _point(Offset offset, Size size) {
    int axis(double value, double span) =>
        ((value / span).clamp(0.0, 1.0) * 65535).round();
    return (axis(offset.dx, size.width), axis(offset.dy, size.height));
  }

  void _pointer(PointerEvent event, Size size, {bool buttonEvent = false}) {
    if (!widget.canInput ||
        size.isEmpty ||
        event.kind != PointerDeviceKind.mouse) {
      return;
    }
    final (x, y) = _point(event.localPosition, size);
    final changed = _buttons ^ event.buttons;
    if (buttonEvent || changed != 0) {
      _cancelMove();
      for (var index = 0; index < 5; index++) {
        final bit = 1 << index;
        if (changed & bit != 0) {
          widget.send(
            widget.viewer,
            DesktopAction.button,
            generation: widget.generation,
            x: x,
            y: y,
            code: widget.swapButtons && index < 2 ? 2 - index : index + 1,
            down: event.buttons & bit != 0,
          );
        }
      }
      _buttons = event.buttons;
      return;
    }
    _latestMove = (x, y);
    final remaining = 4 - (_motion.elapsedMilliseconds - _lastMove);
    if (remaining <= 0) {
      _pendingMove?.cancel();
      _flushMove();
    } else {
      _pendingMove ??= Timer(Duration(milliseconds: remaining), _flushMove);
    }
  }

  void _wheel(Offset position, Offset delta, Size size) {
    if (!widget.canInput || size.isEmpty || !delta.isFinite) return;
    final direction = widget.invertWheel ? -1 : 1;
    final units =
        Offset(delta.dx, -delta.dy) *
            (3 * direction * widget.wheelSpeed / 100) +
        _wheelRemainder;
    final horizontal = units.dx.truncate();
    final vertical = units.dy.truncate();
    _wheelRemainder =
        units - Offset(horizontal.toDouble(), vertical.toDouble());
    if (horizontal == 0 && vertical == 0) return;
    _cancelMove();

    final (x, y) = _point(position, size);
    widget.send(
      widget.viewer,
      DesktopAction.move,
      generation: widget.generation,
      x: x,
      y: y,
    );
    widget.send(
      widget.viewer,
      DesktopAction.wheel,
      generation: widget.generation,
      x: horizontal.clamp(-1200, 1200),
      y: vertical.clamp(-1200, 1200),
    );
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, constraints) {
      if (constraints.maxWidth <= 0 || constraints.maxHeight <= 0) {
        widget.measurements?.detach(this);
        return const SizedBox.shrink();
      }
      final width = widget.frameWidth > 0 ? widget.frameWidth : 1280;
      final height = widget.frameHeight > 0 ? widget.frameHeight : 720;
      final ratio = MediaQuery.devicePixelRatioOf(context);
      final layout = remoteFrameLayout(
        constraints.biggest,
        Size(width.toDouble(), height.toDouble()),
        widget.scale,
        ratio,
        zoomPercent: widget.zoomPercent,
      );
      final windows = defaultTargetPlatform == TargetPlatform.windows;
      final nativePresentation =
          windows || defaultTargetPlatform == TargetPlatform.macOS;
      int physicalExtent(double drawn, double available) {
        final pixels = drawn * ratio;
        final rounded = pixels.round();
        // Keep a fitted rectangle inside the viewport at fractional DPI.
        return windows &&
                drawn <= available &&
                rounded / ratio > available + 1e-6
            ? pixels.floor()
            : rounded;
      }

      final tw = physicalExtent(layout.size.width, constraints.maxWidth);
      final th = physicalExtent(layout.size.height, constraints.maxHeight);
      final resample =
          nativePresentation &&
          layout.filter != FilterQuality.none &&
          (tw != width || th != height) &&
          tw > 0 &&
          th > 0 &&
          tw <= 4096 &&
          th <= 4096 &&
          tw * th <= 4096 * 2304;
      // Match the resampled texture's dimensions so the compositor has no
      // fractional destination edge to scale again.
      final size = windows && resample
          ? Size(tw / ratio, th / ratio)
          : layout.size;
      if (widget.frameWidth > 0 && widget.frameHeight > 0) {
        widget.measurements?.record(this, (
          frame: Size(width.toDouble(), height.toDouble()),
          viewport: constraints.biggest * ratio,
          drawn: size * ratio,
          scale: layout.physicalScale,
          dpr: ratio,
          filter: layout.filter,
        ));
      } else {
        widget.measurements?.detach(this);
      }
      Widget texture = Texture(
        textureId: widget.texture,
        filterQuality: layout.filter,
      );
      if (nativePresentation) {
        texture = _NativeVideoTexture(
          texture: widget.texture,
          source: (width, height),
          target: resample ? (tw, th) : (0, 0),
          liftShadows: widget.liftShadows,
          filter: layout.filter,
        );
      }
      double snap(double available, double drawn) {
        final centered = math.max(0.0, (available - drawn) / 2);
        return (centered * ratio).round() / ratio - centered;
      }

      final surface = Center(
        child: Transform.translate(
          offset: Offset(
            snap(constraints.maxWidth, size.width),
            snap(constraints.maxHeight, size.height),
          ),
          child: _surface(size, texture),
        ),
      );
      if (size.width <= constraints.maxWidth &&
          size.height <= constraints.maxHeight) {
        return surface;
      }
      return Scrollbar(
        controller: _vertical,
        thumbVisibility: size.height > constraints.maxHeight,
        child: SingleChildScrollView(
          controller: _vertical,
          physics: const NeverScrollableScrollPhysics(),
          child: Scrollbar(
            controller: _horizontal,
            thumbVisibility: size.width > constraints.maxWidth,
            notificationPredicate: (notification) =>
                notification.metrics.axis == Axis.horizontal,
            child: SingleChildScrollView(
              controller: _horizontal,
              physics: const NeverScrollableScrollPhysics(),
              scrollDirection: Axis.horizontal,
              child: ConstrainedBox(
                constraints: BoxConstraints(
                  minWidth: constraints.maxWidth,
                  minHeight: constraints.maxHeight,
                ),
                child: surface,
              ),
            ),
          ),
        ),
      );
    },
  );

  void _previewTap(Offset position, Size size, int button) {
    widget.onSelectPreview?.call();
    widget.focus.requestFocus();
    if (!widget.canInput || size.isEmpty) return;
    final (x, y) = _point(position, size);
    for (final down in [true, false]) {
      widget.send(
        widget.viewer,
        DesktopAction.button,
        generation: widget.generation,
        x: x,
        y: y,
        code: widget.swapButtons ? 3 - button : button,
        down: down,
      );
    }
  }

  Widget _surface(Size size, Widget texture) => SizedBox.fromSize(
    size: size,
    child: Focus(
      focusNode: widget.focus,
      onKeyEvent: _key,
      onFocusChange: (focused) {
        if (!focused) _release();
      },
      child: MouseRegion(
        cursor: _usesRemoteCursor ? _cursor : SystemMouseCursors.basic,
        onExit: (_) {
          _cancelMove();
          if (_buttons != 0) _release();
        },
        child: widget.onOpenPreview != null
            ? GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTapUp: (details) =>
                    _previewTap(details.localPosition, size, 1),
                onSecondaryTapUp: (details) =>
                    _previewTap(details.localPosition, size, 2),
                onDoubleTap: widget.onOpenPreview,
                child: Listener(
                  onPointerSignal: (event) {
                    if (widget.canInput &&
                        widget.focus.hasFocus &&
                        event is PointerScrollEvent) {
                      GestureBinding.instance.pointerSignalResolver.register(
                        event,
                        (_) => _wheel(
                          event.localPosition,
                          event.scrollDelta,
                          size,
                        ),
                      );
                    }
                  },
                  child: texture,
                ),
              )
            : Listener(
                behavior: HitTestBehavior.opaque,
                onPointerDown: (event) {
                  if (widget.canInput || widget.onShortcut != null) {
                    widget.focus.requestFocus();
                  }
                  _pointer(event, size, buttonEvent: true);
                },
                onPointerUp: (event) =>
                    _pointer(event, size, buttonEvent: true),
                onPointerCancel: (_) => _release(),
                onPointerMove: (event) => _pointer(event, size),
                onPointerHover: (event) => _pointer(event, size),
                onPointerSignal: (event) {
                  if (event is PointerScrollEvent) {
                    _wheel(event.localPosition, event.scrollDelta, size);
                  }
                },
                onPointerPanZoomUpdate: (event) {
                  if (event.scale == 1 && event.rotation == 0) {
                    _wheel(event.localPosition, -event.localPanDelta, size);
                  }
                },
                child: texture,
              ),
      ),
    ),
  );
}

class _NativeVideoTexture extends StatefulWidget {
  const _NativeVideoTexture({
    required this.texture,
    required this.source,
    required this.target,
    required this.liftShadows,
    required this.filter,
  });

  final int texture;
  final (int, int) source, target;
  final bool liftShadows;
  final FilterQuality filter;

  @override
  State<_NativeVideoTexture> createState() => _NativeVideoTextureState();
}

class _NativeVideoTextureState extends State<_NativeVideoTexture> {
  static const _channel = MethodChannel('dev.nexdesk/m1_texture');
  Timer? _resize;
  int _revision = 0;
  bool _nativeSize = false;

  @override
  void initState() {
    super.initState();
    unawaited(_configure(++_revision));
  }

  @override
  void didUpdateWidget(_NativeVideoTexture old) {
    super.didUpdateWidget(old);
    final sameSource =
        widget.texture == old.texture && widget.source == old.source;
    final sameTone = widget.liftShadows == old.liftShadows;
    if (sameSource && sameTone && widget.target == old.target) return;
    final revision = ++_revision;
    _nativeSize = false;
    _resize?.cancel();
    if (sameSource && sameTone && widget.target != (0, 0)) {
      // While dragging, Flutter can scale the previous texture immediately.
      _resize = Timer(
        const Duration(milliseconds: 80),
        () => _configure(revision),
      );
    } else {
      unawaited(_configure(revision));
    }
  }

  Future<void> _configure(int revision) async {
    var accepted = false;
    try {
      accepted =
          await _channel.invokeMethod<bool>('presentation', {
            'texture': widget.texture,
            'sourceWidth': widget.source.$1,
            'sourceHeight': widget.source.$2,
            'targetWidth': widget.target.$1,
            'targetHeight': widget.target.$2,
            'liftShadows': widget.liftShadows,
          }) ==
          true;
    } on MissingPluginException {
      // Older runners still display the original texture.
    } on PlatformException {
      // The texture may have detached while a new layout was pending.
    }
    if (mounted &&
        revision == _revision &&
        accepted &&
        widget.target != (0, 0)) {
      setState(() => _nativeSize = true);
    }
  }

  @override
  void dispose() {
    _resize?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Texture(
    textureId: widget.texture,
    filterQuality: _nativeSize ? FilterQuality.low : widget.filter,
  );
}
