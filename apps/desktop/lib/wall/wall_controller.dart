import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart' show ThemeMode;
import 'package:flutter/widgets.dart';

import '../devices/device_history.dart';
import '../lan/media_diagnostics.dart';
import '../lan/native_desktop.dart';
import '../lan/session_status.dart';
import '../lan/session_window.dart';
import '../session/session_controller.dart';
import 'synchronized_input.dart';
import 'wall_session.dart';

final class WallController extends ChangeNotifier with WidgetsBindingObserver {
  WallController(this.native, {required this.onEnded, this.appearance}) {
    WidgetsBinding.instance.addObserver(this);
  }

  static const maxSessions = 16;
  final NativeDesktop? native;
  final void Function(String? issue) onEnded;
  final ThemeMode Function()? appearance;
  final _sessions = <SessionTarget, WallSession>{};
  final _visibleTiles = <WallSession, Object>{};
  final _syncTargets = <int>{};
  late final _input = native == null ? null : SynchronizedInput(native!.send);
  final _poller = SessionPoller();
  WallSession? _selected, _focused;
  SessionMediaReport? _lastEndedMedia;
  int _columns = 0;
  bool _showing = false, _appVisible = true, _disposed = false;
  bool _syncEnabled = false, _syncInitialized = false;

  Iterable<WallSession> get sessions => _sessions.values;
  List<WallSession> get tiles =>
      sessions.where((session) => !session.inWindow).toList(growable: false);
  WallSession? get selected => _selected;
  WallSession? get focused => _focused;
  int get columns => _columns;
  int get count => _sessions.length;
  bool get isFull => count >= maxSessions;
  bool contains(SessionTarget target) => _sessions.containsKey(target);
  WallSession? sessionFor(SessionTarget target) => _sessions[target];
  bool get syncEnabled => _syncEnabled;
  bool syncTarget(WallSession session) => _syncTargets.contains(session.viewer);

  Iterable<SessionMediaReport> mediaReports() sync* {
    if (_lastEndedMedia case final report?) yield report;
    for (final session in sessions) {
      if (_mediaReport(session, ended: false) case final report?) {
        yield report;
      }
    }
  }

  SessionMediaReport? _mediaReport(WallSession session, {required bool ended}) {
    try {
      return SessionMediaReport.fromNative(
        session.collaboration?.inspect(session.viewer),
        ended: ended,
        geometry: session.measurements.latest,
      );
    } on FormatException {
      return null;
    }
  }

  void setSyncEnabled(bool enabled) {
    if (_syncEnabled == enabled || _disposed) return;
    _input?.release();
    if (enabled && !_syncInitialized) {
      _syncTargets.addAll(
        tiles.where((s) => s.canControl).map((s) => s.viewer),
      );
      _syncInitialized = true;
    }
    _syncEnabled = enabled;
    _updatePresentation();
    notifyListeners();
  }

  void setSyncTarget(WallSession session, bool selected) {
    if (_disposed || _sessions[session.target] != session) return;
    if (selected && !session.canControl) return;
    _input?.release();
    if (selected) {
      _syncTargets.add(session.viewer);
    } else {
      _syncTargets.remove(session.viewer);
    }
    _syncInitialized = true;
    _updatePresentation();
    notifyListeners();
  }

  WallSession? get _inputSource => _focused ?? _selected;

  Map<int, int> get _inputEligibility {
    final source = _inputSource;
    if (!_showing || !_appVisible || source?.acceptsWallInput != true) {
      return const {};
    }
    return {
      source!.viewer: source.info.generation,
      if (_syncEnabled)
        for (final session in tiles)
          if (session != source &&
              syncTarget(session) &&
              session.acceptsWallInput)
            session.viewer: session.info.generation,
    };
  }

  bool sendInput(
    int viewer,
    DesktopAction action, {
    int generation = 0,
    int x = 0,
    int y = 0,
    int code = 0,
    bool down = false,
  }) {
    if (_disposed) return false;
    if (_inputSource?.viewer != viewer) {
      return action == DesktopAction.release &&
          (native?.send(viewer, action) ?? false);
    }
    return _input?.dispatch(
          viewer,
          action,
          eligible: _inputEligibility,
          generation: generation,
          x: x,
          y: y,
          code: code,
          down: down,
        ) ??
        false;
  }

  int columnsFor(double availableWidth, int count) {
    if (_columns != 0) return _columns;
    if (count < 2) return 1;
    final fitting = ((availableWidth + 16) / 274).floor().clamp(1, 4);
    return math.min(fitting, math.sqrt(count).ceil());
  }

  void setColumns(int count) {
    if (_columns == count || count != 0 && (count < 2 || count > 8)) return;
    _columns = count;
    _updatePresentation();
    notifyListeners();
  }

  void add(SessionWindowLaunch launch) {
    final desktop = native;
    if (desktop == null || _disposed) return;
    final session = WallSession(desktop, launch);
    if (isFull || _sessions.containsKey(session.target)) {
      session.dispose();
      return;
    }
    _sessions[session.target] = session;
    _input?.release();
    _focused = session.fullscreen ? session : null;
    _selected = session;
    _startPoll();
    _updatePresentation();
    notifyListeners();
  }

  bool openTarget(SessionTarget target) {
    final session = _sessions[target];
    if (session == null) return false;
    if (session.inWindow) {
      unawaited(_focusWindow(session));
    } else if (!session.handoff) {
      focus(session);
    }
    return true;
  }

  Future<void> _focusWindow(WallSession session) async {
    if (!await SessionWindow.focus(session.viewer) && !_disposed) {
      windowClosed(session.viewer);
    }
  }

  void select(WallSession session) {
    if (_selected == session) return;
    _input?.release();
    _selected = session;
    _updatePresentation();
    notifyListeners();
  }

  void focus(WallSession session) {
    if (_focused == session || session.inWindow || session.handoff) return;
    _input?.release();
    _focused?.release();
    _selected = _focused = session;
    _updatePresentation();
    notifyListeners();
  }

  void back() {
    if (_focused == null) return;
    _input?.release();
    _focused!.release();
    _focused = null;
    _updatePresentation();
    notifyListeners();
  }

  void show(bool value) {
    if (_showing == value || _disposed) return;
    if (!value) _input?.release();
    _showing = value;
    _updatePresentation();
  }

  void tileVisibility(WallSession session, Object tile, bool visible) {
    if (_disposed || !_sessions.containsKey(session.target)) return;
    if (visible) {
      _visibleTiles[session] = tile;
    } else if (identical(_visibleTiles[session], tile)) {
      _visibleTiles.remove(session);
    }
    _updateSession(session);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _appVisible = switch (state) {
      AppLifecycleState.hidden ||
      AppLifecycleState.paused ||
      AppLifecycleState.detached => false,
      _ => true,
    };
    if (state != AppLifecycleState.resumed) _input?.release();
    _updatePresentation();
  }

  bool _isPreviewingMany = false;
  void _updatePresentation() {
    _isPreviewingMany = _columns != 0 || tiles.length > 1;
    for (final session in sessions) {
      _updateSession(session);
    }
    _input?.reconcile(_inputEligibility);
  }

  void _updateSession(WallSession session) {
    session.present(switch ((
      session == _focused,
      _focused,
      _showing && _appVisible,
    )) {
      (true, _, true) => WallPresentation.full,
      (_, null, true) when _visibleTiles.containsKey(session) =>
        _isPreviewingMany ? WallPresentation.thumbnail : WallPresentation.full,
      (_, _, true) when _syncEnabled && syncTarget(session) =>
        WallPresentation.synchronized,
      _ => WallPresentation.hidden,
    });
  }

  Future<bool> popOut(WallSession session) async {
    _input?.release();
    final opened = await session.openWindow(appearance: appearance);
    if (_disposed || !_sessions.containsKey(session.target)) return opened;
    if (opened) {
      _syncTargets.remove(session.viewer);
      if (_focused == session) _focused = null;
      if (_selected == session) _selected = tiles.firstOrNull ?? session;
    }
    _updatePresentation();
    notifyListeners();
    return opened;
  }

  void windowClosed(int viewer) {
    final candidates = sessions.where((session) => session.viewer == viewer);
    if (candidates.isEmpty) return;
    final session = candidates.first;
    final status = native?.preview.inspect(viewer).status ?? 3;
    if (sessionIssue(status, session) != null) {
      session.inWindow = false;
      _remove(session);
    } else {
      session.reclaimWindow();
      _updatePresentation();
      notifyListeners();
    }
  }

  Future<void> disconnect(WallSession session) async {
    if (session.handoff) return;
    if (session.inWindow && await SessionWindow.requestClose(session.viewer)) {
      return;
    }
    if (!_disposed && _sessions[session.target] == session) {
      session.inWindow = false;
      _remove(session);
    }
  }

  void disconnectAll() {
    final before = count;
    for (final session in tiles) {
      if (!session.handoff) _remove(session, notify: false);
    }
    if (count == before) return;
    _updatePresentation();
    notifyListeners();
    onEnded(null);
  }

  void _startPoll() {
    _poller.ensureStarted(const Duration(milliseconds: 200), () {
      for (final session in tiles) {
        if (session.handoff) continue;
        session.poll();
        if (session.issue case final issue?) {
          _remove(session, issue: '${session.label} · $issue');
        }
      }
      _input?.reconcile(_inputEligibility);
    });
  }

  static String? sessionIssue(int status, WallSession session) =>
      sessionError(status, byId: session.launch.origin != null);

  void _remove(WallSession session, {String? issue, bool notify = true}) {
    if (_sessions[session.target] != session) return;
    _input?.release();
    _lastEndedMedia = _mediaReport(session, ended: true) ?? _lastEndedMedia;
    _syncTargets.remove(session.viewer);
    _sessions.remove(session.target);
    _visibleTiles.remove(session);
    if (_focused == session) _focused = null;
    if (_selected == session) {
      _selected = tiles.firstOrNull ?? sessions.firstOrNull;
    }
    session.dispose();
    if (_sessions.isEmpty) {
      _poller.stop();
    }
    if (notify) {
      _updatePresentation();
      notifyListeners();
      onEnded(issue);
    }
  }

  @override
  void dispose() {
    _input?.release();
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    _poller.stop();
    for (final session in sessions) {
      session.dispose();
    }
    _sessions.clear();
    super.dispose();
  }
}
