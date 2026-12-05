import 'dart:convert';

import 'package:flutter/services.dart';

import '../connection/desktop_settings.dart';
import '../connection/device_id.dart';
import '../connection/session_permissions.dart';
import '../settings/workspace_preferences.dart';

final class SessionWindowLaunch {
  const SessionWindowLaunch({
    required this.viewer,
    required this.address,
    required this.port,
    required this.origin,
    required this.settings,
    required this.saved,
    this.preferences = const WorkspacePreferences(),
    this.permissions,
    this.identity,
    this.preset = const SavedSessionPreset(),
    this.displayName,
    this.fromWall = false,
    this.controlPaused = false,
  });

  static const argument = '--nexdesk-session-window';

  factory SessionWindowLaunch.decode(String argument) {
    final data = jsonDecode(argument) as Map<String, Object?>;
    return SessionWindowLaunch(
      viewer: data['viewer'] as int,
      address: data['address'] as String,
      port: data['port'] as int,
      origin: data['origin'] as String?,
      settings: DesktopSettings.fromJson(
        data['settings'] as Map<String, Object?>,
      ),
      saved: data['saved'] == true,
      preferences: WorkspacePreferences.fromJson(data['preferences']),
      permissions: data['permissions'] == null
          ? null
          : DesktopPermissions.fromJson(data['permissions']),
      identity: data['identity'] as String?,
      preset: SavedSessionPreset.fromJson(data['preset']),
      displayName: data['display_name'] as String?,
      fromWall: data['from_wall'] == true,
      controlPaused: data['control_paused'] == true,
    );
  }

  final int viewer, port;
  final String address;
  final String? origin;
  final DesktopSettings settings;
  final bool saved;
  final WorkspacePreferences preferences;
  final DesktopPermissions? permissions;
  final String? identity;
  final String? displayName;
  final bool fromWall, controlPaused;
  final SavedSessionPreset preset;

  String get label => formatDeviceId(
    displayName ??
        (origin == null
            ? LanTarget(address, port.toString()).endpoint
            : address),
  );

  String encode() => jsonEncode({
    'viewer': viewer,
    'address': address,
    'port': port,
    'origin': origin,
    'settings': settings.toJson(),
    'saved': saved,
    'preferences': preferences.forSession(),
    'permissions': permissions?.toJson(),
    'identity': identity,
    'preset': preset.toJson(),
    'display_name': displayName,
    'from_wall': fromWall,
    'control_paused': controlPaused,
  });
}

abstract final class SessionWindow {
  static const _channel = MethodChannel('dev.nexdesk/session_window');

  static Future<bool> open(SessionWindowLaunch launch, String title) =>
      _operation('open', {
        'id': launch.viewer,
        'title': title,
        'launch': launch.encode(),
      });

  static Future<bool> focus(int viewer) => _operation('focus', viewer);

  static Future<bool> requestClose(int viewer) =>
      _operation('requestClose', viewer);

  static Future<bool> close() => _operation('close');
  static Future<bool> minimize() => _operation('minimize');
  static Future<bool> fitFrame(int width, int height) =>
      _operation('fitFrame', [width, height]);

  static Future<Map<String, Object?>?> Function(Map<Object?, Object?>)?
  _displayHandler;

  /// Session engines send only a single local display preference to the home engine.
  static Future<Map<String, Object?>?> displayPreferences([
    String? key,
    Object? value,
  ]) async {
    final change = <String, Object?>{
      'key': ?key,
      if (key != null) 'value': value,
    };
    if (_displayHandler case final handler?) return handler(change);
    try {
      return await _channel.invokeMapMethod<String, Object?>(
        'displayPreferences',
        change,
      );
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    }
  }

  static void onClosed(
    void Function(int)? callback, {
    Future<Map<String, Object?>?> Function(Map<Object?, Object?>)?
    displayPreferences,
  }) {
    _displayHandler = displayPreferences;
    _channel.setMethodCallHandler(
      callback == null
          ? null
          : (call) async {
              if (call.method == 'displayPreferences' &&
                  call.arguments is Map) {
                return displayPreferences?.call(call.arguments as Map);
              }
              if (call.method == 'closed' && call.arguments is int) {
                callback(call.arguments as int);
              }
            },
    );
  }

  static void onCloseRequested(Future<void> Function()? callback) {
    _channel.setMethodCallHandler(
      callback == null
          ? null
          : (call) async {
              if (call.method == 'requestClose') await callback();
            },
    );
  }

  static Future<bool> _operation(String method, [Object? arguments]) async {
    try {
      return await _channel.invokeMethod<bool>(method, arguments) == true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }
}
