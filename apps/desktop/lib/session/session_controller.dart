import 'dart:async';

import '../lan/native_collaboration.dart';
import '../lan/native_desktop.dart';
import '../lan/session_status.dart';
import '../preview/native_preview.dart';

typedef SessionUpdate = ({
  bool changed,
  bool displayChanged,
  bool reconnecting,
  bool lostReady,
  bool releaseInput,
  bool sourceChanged,
  bool gainedGrant,
});

/// Samples the same native session for either a wall tile or an owned window.
final class SessionController {
  SessionController(this.native, {required this.byId});

  final NativeDesktop native;
  final bool byId;
  final quality = SessionQualityQueue();
  int? _viewer;
  PreviewState frames = const PreviewState();
  DesktopInfo info = const DesktopInfo();
  ToolbarState toolbar = (grant: null, volume: 0);
  Timer? _selectTimeout;

  bool get ready => frames.status == 2;
  String? get issue => sessionError(frames.status, byId: byId);
  bool get switchingDisplay => _selectTimeout != null;

  void attach(int viewer) {
    clear();
    _viewer = viewer;
    frames = const PreviewState(status: 1);
  }

  void clear() {
    _viewer = null;
    quality.invalidate();
    _clearSelection();
    frames = const PreviewState();
    info = const DesktopInfo();
    toolbar = (grant: null, volume: 0);
  }

  SessionUpdate refresh({bool details = true}) {
    final viewer = _viewer!;
    final previousFrame = frames;
    final previousInfo = info;
    final previousToolbar = toolbar;
    frames = native.preview.inspect(viewer);
    if (details) info = native.inspect(viewer);
    if (!ready) {
      toolbar = (grant: null, volume: toolbar.volume);
    } else if (native.collaboration case final backend? when details) {
      toolbar = backend.toolbarState(viewer);
    }
    final displayChanged = info.generation != previousInfo.generation;
    final reconnecting = frames.status == 11 && previousFrame.status != 11;
    final lostReady = previousFrame.status == 2 && !ready;
    final endedSelection = (displayChanged || !ready) && switchingDisplay;
    if (endedSelection) _clearSelection();
    return (
      changed:
          endedSelection ||
          frames.status != previousFrame.status ||
          frames.width != previousFrame.width ||
          frames.height != previousFrame.height ||
          !info.matches(previousInfo) ||
          toolbar != previousToolbar,
      displayChanged: displayChanged,
      reconnecting: reconnecting,
      lostReady: lostReady,
      releaseInput:
          displayChanged ||
          reconnecting ||
          previousInfo.canInput && !info.canInput,
      sourceChanged:
          info.sourceWidth > 0 &&
          (previousInfo.selected != info.selected ||
              previousInfo.sourceWidth != info.sourceWidth ||
              previousInfo.sourceHeight != info.sourceHeight),
      gainedGrant: previousToolbar.grant == null && toolbar.grant != null,
    );
  }

  void setVolume(int level) => toolbar = (grant: toolbar.grant, volume: level);

  void release() {
    if (_viewer case final viewer?) native.send(viewer, DesktopAction.release);
  }

  void selectDisplay(String id, void Function() changed) {
    final viewer = _viewer;
    if (viewer == null || !ready || switchingDisplay || id == info.selected) {
      return;
    }
    release();
    if (!native.send(
      viewer,
      DesktopAction.select,
      generation: info.generation,
      display: id,
    )) {
      return;
    }
    _selectTimeout = Timer(const Duration(seconds: 3), () {
      _selectTimeout = null;
      changed();
    });
    changed();
  }

  void _clearSelection() {
    _selectTimeout?.cancel();
    _selectTimeout = null;
  }
}

/// One cadence per independent window or wall batch.
final class SessionPoller {
  Timer? _timer;

  void start(Duration interval, void Function() sample) {
    stop();
    ensureStarted(interval, sample);
  }

  void ensureStarted(Duration interval, void Function() sample) =>
      _timer ??= Timer.periodic(interval, (_) => sample());

  void stop() {
    _timer?.cancel();
    _timer = null;
  }
}

/// Serializes quality writes and cancels retries when a session is replaced.
final class SessionQualityQueue {
  Future<void> _tail = Future.value();
  Timer? _retry;
  int _attempt = 0;
  int revision = 0;

  Future<void> get settled => _tail;
  bool get waiting => _retry != null;

  Future<T> run<T>(Future<T> Function() action) {
    final result = _tail.then((_) => action());
    _tail = result.then<void>((_) {}, onError: (Object _, StackTrace _) {});
    return result;
  }

  bool retry(void Function() resume, {int? limit}) {
    if (_retry != null || (limit != null && _attempt >= limit)) return false;
    final delay = Duration(seconds: (1 << _attempt).clamp(1, 30));
    _attempt = (_attempt + 1).clamp(0, 5);
    _retry = Timer(delay, () {
      _retry = null;
      resume();
    });
    return true;
  }

  void resetRetry() {
    _retry?.cancel();
    _retry = null;
    _attempt = 0;
  }

  void invalidate() {
    revision++;
    resetRetry();
  }
}
