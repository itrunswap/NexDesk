import 'package:flutter/material.dart' show ThemeMode;
import 'package:flutter/services.dart';

import '../connection/video_quality.dart';
import '../lan/native_desktop.dart';

enum SessionShortcut {
  fullscreen('切换全屏 / 窗口模式', LogicalKeyboardKey.keyF),
  wall('返回屏幕墙', LogicalKeyboardKey.keyW),
  windowsSecurity('向远端发送 Ctrl + Alt + Del', LogicalKeyboardKey.end),
  synchronize('切换群控同步开关', LogicalKeyboardKey.keyS),
  nextDisplay('快速切换远端显示器', LogicalKeyboardKey.keyM);

  const SessionShortcut(this.label, this.defaultKey);
  final String label;
  final LogicalKeyboardKey defaultKey;

  SessionHotkey get defaultBinding => SessionHotkey(defaultKey.keyId, 3);
}

final class SessionHotkey {
  const SessionHotkey(this.key, this.modifiers);

  final int key, modifiers;

  static int activeModifiers() {
    final keyboard = HardwareKeyboard.instance;
    return (keyboard.isControlPressed ? 1 : 0) |
        (keyboard.isAltPressed ? 2 : 0) |
        (keyboard.isShiftPressed ? 4 : 0) |
        (keyboard.isMetaPressed ? 8 : 0);
  }

  LogicalKeyboardKey get logicalKey => LogicalKeyboardKey(key);

  String get label => [
    if (modifiers & 1 != 0) 'Ctrl',
    if (modifiers & 2 != 0) 'Alt',
    if (modifiers & 4 != 0) 'Shift',
    if (modifiers & 8 != 0) 'Meta',
    logicalKey.keyLabel.toUpperCase(),
  ].join(' + ');

  Map<String, int> toJson() => {'key': key, 'modifiers': modifiers};
}

final class WorkspacePreferences {
  const WorkspacePreferences([this._values = const {}]);

  factory WorkspacePreferences.fromJson(Object? value) {
    if (value is! Map) return const WorkspacePreferences();
    return WorkspacePreferences(
      Map<String, Object?>.of(value.cast<String, Object?>())
        ..remove('theme_preset'),
    );
  }

  final Map<String, Object?> _values;

  T? get<T>(String key) {
    final value = _values[key];
    return value is T ? value : null;
  }

  bool enabled(String key, {bool defaultValue = false}) =>
      get<bool>(key) ?? defaultValue;

  int get wheelSpeed => get<int>('wheel_speed') ?? 100;
  bool get rememberPresets => enabled('remember_presets', defaultValue: true);
  bool get savePasswords => enabled('save_passwords', defaultValue: true);
  ThemeMode get themeMode => switch (get<String>('theme_mode')) {
    'light' => ThemeMode.light,
    'dark' => ThemeMode.dark,
    _ => ThemeMode.system,
  };

  WorkspacePreferences withValue(String key, Object? value) =>
      WorkspacePreferences({..._values, key: value});

  WorkspacePreferences withThemeMode(ThemeMode mode) =>
      withValue('theme_mode', mode.name);

  Map<String, Object?> toJson() =>
      {..._values, 'theme_mode': themeMode.name}..remove('theme_preset');
  Map<String, Object?> forSession() => toJson()..remove('proxy');

  SessionHotkey shortcut(SessionShortcut action) {
    final bindings = get<List>('shortcuts');
    final binding = bindings != null && bindings.length > action.index
        ? bindings[action.index]
        : null;
    if (binding is Map &&
        binding['key'] is int &&
        binding['modifiers'] is int) {
      return SessionHotkey(binding['key'] as int, binding['modifiers'] as int);
    }
    return action.defaultBinding;
  }

  WorkspacePreferences withShortcut(
    SessionShortcut action,
    SessionHotkey binding,
  ) {
    return withValue('shortcuts', [
      for (final existing in SessionShortcut.values)
        (existing == action ? binding : shortcut(existing)).toJson(),
    ]);
  }

  VideoQuality videoQuality(VideoQuality existing) {
    final selection = get<int>('quality');
    final fps = get<int>('fps') ?? existing.fps;
    final quality =
        selection != null &&
            selection >= 0 &&
            selection < SessionQualityPreset.values.length
        ? SessionQualityPreset.values[selection].at(fps)
        : existing.withCaps(fps: fps);
    final limit = get<int>('bandwidth');
    return (limit == null
            ? quality
            : quality.withMaxMbps(limit == 0 ? null : limit))
        .withCaps(
          fixedFps: get<bool>('fixed_fps') ?? existing.fixedFps,
          lowLatency: get<bool>('low_latency') ?? existing.lowLatency,
          chroma444: get<bool>('chroma_444') ?? existing.chroma444,
        );
  }
}

final class SavedSessionPreset {
  const SavedSessionPreset({
    this.fullscreen,
    this.scale,
    this.zoomPercent,
    this.liftShadows,
    this.quality,
    this.volume,
  });

  factory SavedSessionPreset.fromJson(Object? value) {
    if (value is! Map) return const SavedSessionPreset();
    final quality = value['quality'];
    return SavedSessionPreset(
      fullscreen: value['fullscreen'] as bool?,
      scale: value['scale'] as int?,
      zoomPercent: value['zoom_percent'] as int?,
      liftShadows: value['lift_shadows'] as bool?,
      quality: quality is Map
          ? VideoQuality.fromJson(quality.cast<String, Object?>())
          : null,
      volume: value['volume'] as int?,
    );
  }

  final bool? fullscreen, liftShadows;
  final int? scale, volume, zoomPercent;
  final VideoQuality? quality;

  Map<String, Object?> toJson() => {
    'fullscreen': fullscreen,
    'scale': scale,
    if (zoomPercent != null) 'zoom_percent': zoomPercent,
    'lift_shadows': liftShadows,
    'quality': quality?.toJson(),
    'volume': volume,
  };

  static Future<SavedSessionPreset> load(
    NativeDesktop native,
    String? origin,
    String? identity,
  ) async {
    if (identity == null) return const SavedSessionPreset();
    return SavedSessionPreset.fromJson(
      await native.local({
        'operation': 'session_preset',
        'mode': origin == null ? 'lan' : 'id',
        'identity': identity,
      }),
    );
  }

  Future<void> save(NativeDesktop native, String? origin, String identity) =>
      native.local({
        'operation': 'save_session_preset',
        'mode': origin == null ? 'lan' : 'id',
        'identity': identity,
        'preset': toJson(),
      });
}
