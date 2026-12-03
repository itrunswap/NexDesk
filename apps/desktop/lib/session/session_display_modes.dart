import 'dart:async';

import 'package:flutter/widgets.dart';

import '../lan/native_collaboration.dart';
import '../lan/physical_display_mode.dart';
import 'session_display_controller.dart';

export '../lan/physical_display_mode.dart' show PhysicalDisplayMode;

final class DisplayPreview {
  const DisplayPreview(
    this.token,
    this.mode,
    this.deadline,
    this.previousGeneration,
  );
  final int token, previousGeneration;
  final PhysicalDisplayMode mode;
  final DateTime deadline;
}

final class SessionDisplayModes extends ChangeNotifier {
  SessionDisplayModes(this.session) : _viewer = session.viewer;
  final int _viewer;
  final SessionDisplayController session;

  String _display = '';
  final _originals = <String, PhysicalDisplayMode>{};
  final _initialized = <String>{};
  List<PhysicalDisplayMode> choices = const [];
  PhysicalDisplayMode? current, remembered;
  DisplayPreview? preview;
  Timer? _countdown;
  bool _disposed = false;
  int _viewRevision = 0;
  bool busy = false, remember = false;
  String? issue;

  bool get supported =>
      session.allows(CollaborationCapability.display) &&
      session.info.selected.isNotEmpty &&
      session.displayAvailable &&
      !session.switchingDisplay;
  PhysicalDisplayMode? get original => _originals[session.info.selected];
  int get seconds => preview == null
      ? 0
      : ((preview!.deadline.difference(DateTime.now()).inMilliseconds + 999) ~/
                1000)
            .clamp(0, 15);

  bool get canConfirm =>
      preview != null &&
      seconds > 0 &&
      supported &&
      session.info.selected == _display &&
      session.info.generation != preview!.previousGeneration &&
      session.info.sourceWidth == preview!.mode.width &&
      session.info.sourceHeight == preview!.mode.height;

  Future<void> load({Size? autoMatch}) async {
    if (_disposed || busy || !supported || preview != null) return;
    final backend = session.collaboration!;
    final display = session.info.selected;
    final revision = _viewRevision;
    if (_display != display) {
      choices = const [];
      current = null;
      remembered = null;
      _display = display;
    }
    busy = true;
    issue = null;
    notifyListeners();
    PhysicalDisplayMode? automatic;
    try {
      final response = await backend.remote(
        _viewer,
        'modes',
        fields: {'display': display},
      );
      if (_disposed ||
          revision != _viewRevision ||
          session.info.selected != display) {
        return;
      }
      final data = response['ok'];
      if (data is! Map) throw const CollaborationIssue('invalid');
      current = PhysicalDisplayMode.parse(data['current']);
      if (current case final mode?) _originals.putIfAbsent(display, () => mode);
      if (data['choices'] case final List values) {
        choices = values
            .map(PhysicalDisplayMode.parse)
            .nonNulls
            .toList(growable: false);
      }
      remembered = PhysicalDisplayMode.parse(response['remembered']);
      if (!_initialized.contains(display) && autoMatch != null) {
        _initialized.add(display);
        automatic = session.preferences.rememberPresets ? remembered : null;
        if (automatic == null &&
            session.preferences.enabled('match_local_resolution')) {
          automatic = nearest(autoMatch);
        }
      }
    } on CollaborationIssue catch (error) {
      if (!_disposed && revision == _viewRevision) issue = error.message;
    } finally {
      busy = false;
      if (!_disposed) notifyListeners();
    }
    if (automatic != null && !_disposed && revision == _viewRevision) {
      await apply(automatic, keepAsPreset: automatic == remembered);
    }
  }

  PhysicalDisplayMode? exact(int width, int height) {
    final active = current;
    PhysicalDisplayMode? best =
        active?.width == width && active?.height == height ? active : null;
    for (final mode in choices) {
      if (mode.width == width &&
          mode.height == height &&
          (best == null || mode.refresh > best.refresh)) {
        best = mode;
      }
    }
    return best;
  }

  List<PhysicalDisplayMode> get distinctSizes {
    final best = <(int, int), PhysicalDisplayMode>{};
    for (final mode in choices) {
      final size = (mode.width, mode.height);
      if (mode.refresh > (best[size]?.refresh ?? -1)) best[size] = mode;
    }
    return best.values.toList()..sort((a, b) {
      final width = b.width.compareTo(a.width);
      return width == 0 ? b.height.compareTo(a.height) : width;
    });
  }

  PhysicalDisplayMode? nearest(Size display) =>
      PhysicalDisplayMode.nearest(choices, display, current: current);

  Future<void> apply(
    PhysicalDisplayMode mode, {
    bool keepAsPreset = false,
  }) async {
    if (_disposed ||
        !supported ||
        preview != null ||
        busy ||
        _display != session.info.selected ||
        mode == current) {
      return;
    }
    busy = true;
    issue = null;
    final display = session.info.selected;
    final revision = _viewRevision;
    final generation = session.info.generation;
    final backend = session.collaboration!;
    session.release();
    notifyListeners();
    try {
      final response = await backend.remote(
        _viewer,
        'apply',
        fields: {'display': display, 'mode': mode.toJson()},
      );
      if (response['ok'] case {
        'token': final int token,
        'mode': final Map actual,
        'expires_ms': final int expires,
      }) {
        if (_disposed ||
            revision != _viewRevision ||
            session.info.selected != display) {
          await backend.remote(_viewer, 'rollback', fields: {'token': token});
          return;
        }
        final duration = Duration(milliseconds: expires.clamp(0, 15000));
        preview = DisplayPreview(
          token,
          PhysicalDisplayMode.parse(actual) ?? mode,
          DateTime.now().add(duration),
          generation,
        );
        remember = keepAsPreset;
        _countdown = Timer.periodic(const Duration(seconds: 1), (timer) {
          if (seconds == 0 || timer.tick * 1000 >= duration.inMilliseconds) {
            _clearPreview();
            if (!busy) unawaited(load());
          }
          notifyListeners();
        });
      } else {
        throw const CollaborationIssue('invalid');
      }
    } on CollaborationIssue catch (error) {
      if (!_disposed && revision == _viewRevision) issue = error.message;
    } finally {
      busy = false;
      if (!_disposed) notifyListeners();
    }
  }

  void _clearPreview() {
    _countdown?.cancel();
    _countdown = null;
    preview = null;
  }

  Future<void> finish({required bool confirm}) async {
    final trial = preview;
    if (_disposed || trial == null || busy || confirm && !canConfirm) return;
    final revision = _viewRevision;
    busy = true;
    issue = null;
    notifyListeners();
    var reload = false;
    try {
      final response = await session.collaboration!.remote(
        _viewer,
        confirm ? 'confirm' : 'rollback',
        fields: {'token': trial.token},
        remember: confirm && remember,
      );
      if (_disposed || revision != _viewRevision) return;
      if (confirm) {
        current = trial.mode;
        if (response['warning'] != null) issue = '分辨率已确认。本机无法记住此次选择。';
      }
      reload = !confirm;
      _clearPreview();
    } on CollaborationIssue catch (error) {
      if (_disposed || revision != _viewRevision) {
        // An unanswered confirmation may still have a live preview on the host.
        if (error.code != 'expired') await _rollback(trial.token);
        return;
      }
      issue = error.message;
      if (error.code == 'expired') _clearPreview();
      reload = preview == null;
    } finally {
      busy = false;
      if (!_disposed) notifyListeners();
    }
    if (reload && !_disposed && revision == _viewRevision) await load();
  }

  void setRemember(bool value) {
    remember = value;
    notifyListeners();
  }

  void leaveView() {
    if (_disposed) return;
    _viewRevision++;
    final token = preview?.token;
    _clearPreview();
    // A pending finish owns its token until its reply arrives.
    if (token != null && !busy) {
      busy = true;
      unawaited(
        _rollback(token).whenComplete(() {
          busy = false;
          if (!_disposed) notifyListeners();
        }),
      );
    }
  }

  Future<void> _rollback(int token) async {
    try {
      await session.collaboration?.remote(
        _viewer,
        'rollback',
        fields: {'token': token},
      );
    } on CollaborationIssue {
      // The host also expires the trial if it cannot acknowledge the rollback.
    }
  }

  @override
  void dispose() {
    leaveView();
    _disposed = true;
    super.dispose();
  }
}
