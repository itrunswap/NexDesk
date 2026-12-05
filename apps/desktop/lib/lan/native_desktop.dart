import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:isolate';

import 'package:ffi/ffi.dart';
import 'package:flutter/foundation.dart' show listEquals;

import '../preview/native_preview.dart';
import 'connection_password.dart';
import '../connection/password_policy.dart';
import 'native_collaboration.dart';
import 'native_json.dart';

typedef _CursorPort = bool Function(int, int, ffi.Pointer<NativePost>);

typedef _Connect = int Function(
  ffi.Pointer<ffi.Uint8>,
  int,
  int,
  ffi.Pointer<ffi.Uint8>,
  int,
  int,
);
typedef _Action = bool Function(
  int,
  int,
  int,
  int,
  int,
  int,
  bool,
  ffi.Pointer<ffi.Uint8>,
  int,
);
typedef _Read = int Function(int, ffi.Pointer<ffi.Uint8>, int);
typedef _DirectoryConnect = int Function(ffi.Pointer<ffi.Uint8>, int);
typedef _Local = int Function(
  ffi.Pointer<ffi.Uint8>,
  int,
  ffi.Pointer<ffi.Uint8>,
  int,
);

enum DesktopAction {
  move(1),
  button(2),
  wheel(3),
  key(4),
  release(5),
  select(6);

  const DesktopAction(this.code);
  final int code;
}

interface class NativeDesktop {
  static const _autoConfirmIdentity = 16;
  static const _securityPassword = 32;
  static const _rendersSystemCursor = 64;

  NativeDesktop._(this.preview, ffi.DynamicLibrary library)
    : _cursorPort = _loadCursorPort(library),
      _json = NativeJson.tryLoad(library),
      collaboration = NativeCollaboration.tryLoad(library),
      _directory = _loadDirectory(library),
      _connect = library
          .lookupFunction<
            ffi.Uint64 Function(
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
              ffi.Uint16,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
              ffi.Uint32,
            ),
            _Connect
          >('nexdesk_m2_connect'),
      _trust = library
          .lookupFunction<ffi.Bool Function(ffi.Uint64), bool Function(int)>(
            'nexdesk_m2_trust',
          ),
      _action = library
          .lookupFunction<
            ffi.Bool Function(
              ffi.Uint64,
              ffi.Int32,
              ffi.Uint64,
              ffi.Int32,
              ffi.Int32,
              ffi.Uint32,
              ffi.Bool,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
            ),
            _Action
          >('nexdesk_m2_action'),
      _info = library
          .lookupFunction<
            ffi.Size Function(ffi.Uint64, ffi.Pointer<ffi.Uint8>, ffi.Size),
            _Read
          >('nexdesk_m2_info') {
    _snapshot = _json?.open('nexdesk_m2_info_snapshot');
  }

  final NativePreview preview;
  final NativeCollaboration? collaboration;
  final _DirectoryConnect? _directory;
  final _CursorPort? _cursorPort;
  final _Connect _connect;

  static _CursorPort? _loadCursorPort(ffi.DynamicLibrary library) {
    if (!library.providesSymbol('nexdesk_m2_cursor_port')) return null;
    return library.lookupFunction<
      ffi.Bool Function(ffi.Uint64, ffi.Int64, ffi.Pointer<NativePost>),
      _CursorPort
    >('nexdesk_m2_cursor_port');
  }

  /// VM-owned native ports stay safe across widget disposal and isolate shutdown.
  Stream<int> cursorChanges(int viewer) {
    final register = _cursorPort;
    if (register == null) return const Stream.empty();
    late final ReceivePort port;
    late final StreamController<int> changes;
    late final int portId;
    changes = StreamController<int>(
      onListen: () {
        port = ReceivePort();
        portId = port.sendPort.nativePort;
        port.listen((value) {
          if (value is int) changes.add(value);
        });
        if (!register(viewer, portId, ffi.NativeApi.postCObject.cast())) {
          port.close();
          changes.close();
        }
      },
      onCancel: () {
        register(viewer, portId, ffi.nullptr);
        port.close();
      },
    );
    return changes.stream;
  }

  final bool Function(int) _trust;
  final _Action _action;
  final _Read _info;
  final NativeJson? _json;
  late final JsonOpen? _snapshot;

  bool get supportsDirectory => _directory != null;

  static _DirectoryConnect? _loadDirectory(ffi.DynamicLibrary library) {
    try {
      return library.lookupFunction<
        ffi.Uint64 Function(ffi.Pointer<ffi.Uint8>, ffi.Size),
        _DirectoryConnect
      >('nexdesk_m4_connect');
    } on ArgumentError {
      return null;
    }
  }

  static NativeDesktop? tryLoad(NativePreview? preview) {
    if (preview == null) return null;
    try {
      return NativeDesktop._(
        preview,
        ffi.DynamicLibrary.open(preview.libraryPath),
      );
    } on ArgumentError {
      return null;
    }
  }

  int connectTarget(
    String address,
    int port,
    String? origin,
    ConnectionPassword password, {
    bool forceRelay = false,
  }) => origin == null
      ? connect(
          address,
          port,
          password.code,
          control: password.control,
          remember: password.remember,
          stored: password.stored,
          security: password.security,
          capabilities: password.capabilities,
          deviceAuthorization: password.deviceAuthorization,
          autoConfirmIdentity: true,
        )
      : connectDirectory(
          origin,
          address,
          password.code,
          control: password.control,
          remember: password.remember,
          stored: password.stored,
          security: password.security,
          capabilities: password.capabilities,
          deviceAuthorization: password.deviceAuthorization,
          autoConfirmIdentity: true,
          forceRelay: forceRelay,
        );

  int connectDirectory(
    String origin,
    String device,
    String code, {
    required bool control,
    required bool remember,
    required bool stored,
    required int capabilities,
    bool deviceAuthorization = false,
    bool autoConfirmIdentity = false,
    bool security = false,
    bool forceRelay = false,
  }) {
    final connect = _directory;
    if (connect == null ||
        (!stored &&
            !(security
                ? isSecurityPassword(code)
                : isTemporaryPassword(code)))) {
      return 0;
    }
    final data = utf8.encode(
      jsonEncode({
        'origin': origin,
        'device': device,
        'code': code,
        'flags':
            (control ? 1 : 0) |
            (remember ? 2 : 0) |
            (stored ? 4 : 0) |
            (deviceAuthorization ? 8 : 0) |
            (autoConfirmIdentity ? _autoConfirmIdentity : 0) |
            (security ? _securityPassword : 0) |
            (_cursorPort == null ? 0 : _rendersSystemCursor),
        'capabilities': capabilities,
        if (forceRelay) 'force_relay': true,
      }),
    );
    try {
      return using((arena) {
        final payload = _bytes(arena, data);
        try {
          return connect(payload, data.length);
        } finally {
          payload.asTypedList(data.length).fillRange(0, data.length, 0);
        }
      });
    } finally {
      data.fillRange(0, data.length, 0);
    }
  }

  int connect(
    String address,
    int port,
    String code, {
    required bool control,
    required bool remember,
    required bool stored,
    int? capabilities,
    bool deviceAuthorization = false,
    bool autoConfirmIdentity = false,
    bool security = false,
  }) {
    final endpoint = utf8.encode(address);
    final secret = utf8.encode(code);
    try {
      if (endpoint.length > 128 ||
          port < 1 ||
          port > 65535 ||
          (!stored &&
              !(security
                  ? isSecurityPassword(code)
                  : isTemporaryPassword(code)))) {
        return 0;
      }
      return using((arena) {
        final temporary = _bytes(arena, secret);
        try {
          final flags =
              (control ? 1 : 0) |
              (remember ? 2 : 0) |
              (stored ? 4 : 0) |
              (deviceAuthorization ? 8 : 0) |
              (autoConfirmIdentity ? _autoConfirmIdentity : 0) |
              (security ? _securityPassword : 0) |
              (_cursorPort == null ? 0 : _rendersSystemCursor);
          if (capabilities != null && collaboration != null) {
            return collaboration!.connect(
              _bytes(arena, endpoint),
              endpoint.length,
              port,
              temporary,
              secret.length,
              flags,
              capabilities,
            );
          }
          return _connect(
            _bytes(arena, endpoint),
            endpoint.length,
            port,
            temporary,
            secret.length,
            flags,
          );
        } finally {
          if (secret.isNotEmpty) {
            temporary.asTypedList(secret.length).fillRange(0, secret.length, 0);
          }
        }
      });
    } finally {
      secret.fillRange(0, secret.length, 0);
    }
  }

  bool trust(int viewer) => _trust(viewer);

  bool send(
    int viewer,
    DesktopAction action, {
    int generation = 0,
    int x = 0,
    int y = 0,
    int code = 0,
    bool down = false,
    String display = '',
  }) {
    if (display.isEmpty) {
      return _action(
        viewer,
        action.code,
        generation,
        x,
        y,
        code,
        down,
        ffi.nullptr,
        0,
      );
    }
    final bytes = utf8.encode(display);
    return using(
      (arena) => _action(
        viewer,
        action.code,
        generation,
        x,
        y,
        code,
        down,
        _bytes(arena, bytes),
        bytes.length,
      ),
    );
  }

  DesktopInfo inspect(int viewer) {
    final snapshot = _snapshot;
    final value = snapshot != null
        ? _json?.read(snapshot(viewer))
        : using((arena) {
            const capacity = 64 * 1024;
            final output = arena<ffi.Uint8>(capacity);
            final count = _info(viewer, output, capacity);
            return count == 0 ? null : decodeNativeJson(output, count);
          });
    return value == null ? const DesktopInfo() : DesktopInfo.fromJson(value);
  }

  Future<Object?> local(Map<String, Object?> request) {
    final path = preview.libraryPath;
    return Isolate.run(() => _localOperation(path, request));
  }
}

Object? _localOperation(String path, Map<String, Object?> request) {
  final library = ffi.DynamicLibrary.open(path);
  final json = NativeJson.tryLoad(library);
  final snapshot = json?.exchange('nexdesk_m2_local_snapshot');
  final exchange = snapshot != null
      ? null
      : library.lookupFunction<
          ffi.Size Function(
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
            ffi.Pointer<ffi.Uint8>,
            ffi.Size,
          ),
          _Local
        >('nexdesk_m2_local');
  final bytes = utf8.encode(jsonEncode(request));
  return using((arena) {
    final input = _bytes(arena, bytes);
    try {
      Map<String, Object?>? reply;
      if (snapshot != null) {
        reply = json?.read(snapshot(input, bytes.length));
      } else if (exchange != null) {
        const capacity = 64 * 1024;
        final result = arena<ffi.Uint8>(capacity);
        final count = exchange(input, bytes.length, result, capacity);
        if (count != 0) reply = decodeNativeJson(result, count);
      }
      if (reply == null) throw LocalSettingsIssue('invalid_request');
      if (reply['error'] case final String code) throw LocalSettingsIssue(code);
      return reply['ok'];
    } finally {
      if (bytes.isNotEmpty) {
        input.asTypedList(bytes.length).fillRange(0, bytes.length, 0);
        bytes.fillRange(0, bytes.length, 0);
      }
    }
  });
}

ffi.Pointer<ffi.Uint8> _bytes(Arena arena, List<int> bytes) {
  if (bytes.isEmpty) return ffi.nullptr;
  final data = arena<ffi.Uint8>(bytes.length);
  data.asTypedList(bytes.length).setAll(0, bytes);
  return data;
}

final class LocalSettingsIssue extends StateError {
  LocalSettingsIssue(this.code) : super(_message(code));
  final String code;

  static String _message(String code) => switch (code) {
    'data_directory_unavailable' => '无法打开 邻窗 Twinsill 数据目录。',
    'database_unavailable' => '本机设置数据库暂时不可用。',
    'credentials_unavailable' => '无法访问系统凭据库。',
    'credential_lock_unavailable' => '无法锁定本机凭据，请稍后重试。',
    'invalid_settings' => '设置内容无效。',
    'invalid_request' => '本机设置请求无效。',
    'invalid_pairing' => '已保存的配对信息无效。',
    'invalid_controller' => '控制端身份无效或凭据不可用。',
    'limit' => '设置结果超过可读取的大小。',
    _ => '无法访问本机设置或系统凭据。',
  };

  @override
  String toString() => message;
}

final class DesktopInfo {
  const DesktopInfo({
    this.identity,
    this.generation = 0,
    this.canInput = false,
    this.mediaInterrupted = false,
    this.selected = '',
    this.displays = const [],
    this.notice = '',
    this.sourceWidth = 0,
    this.sourceHeight = 0,
    this.route,
    this.transportEngine,
    this.fecRecoveredShards,
    this.rttMs,
    this.decodeFps,
    this.receiveKbps,
    this.videoCodec,
    this.chroma444 = false,
    this.chroma444Available = false,
    this.hardwareEncoding,
    this.captureZeroCopy,
    this.h264Profile,
    this.renderBackend,
    this.decodeMs,
    this.renderMs,
    this.os = '',
    this.appVersion = '',
    this.storageFailed = false,
    this.savedCredentials,
  });

  factory DesktopInfo.fromJson(Map<String, Object?> json) {
    final data = json['desktop'] as Map? ?? const {};
    final displays = data['displays'] as List? ?? const [];
    return DesktopInfo(
      identity: json['identity'] as String?,
      generation: data['generation'] as int? ?? 0,
      canInput: data['can_input'] == true,
      mediaInterrupted: json['media_interrupted'] == true,
      selected: data['selected'] as String? ?? '',
      displays: displays
          .whereType<Map>()
          .map(
            (display) => DisplayChoice(
              display['id'] as String,
              display['label'] as String,
            ),
          )
          .toList(growable: false),
      notice: data['notice'] as String? ?? '',
      sourceWidth: data['width'] as int? ?? 0,
      sourceHeight: data['height'] as int? ?? 0,
      route: json['route'] as String?,
      transportEngine: json['transport_engine'] as String?,
      fecRecoveredShards: json['fec_recovered_shards'] as int?,
      rttMs: (json['rtt_ms'] as num?)?.toDouble(),
      decodeFps: (json['decode_fps'] as num?)?.toDouble(),
      receiveKbps: (json['receive_kbps'] as num?)?.toDouble(),
      videoCodec: json['video_codec'] as String?,
      chroma444: json['chroma_444'] == true,
      chroma444Available: json['chroma_444_available'] == true,
      hardwareEncoding: data['hardware_encoding'] as bool?,
      captureZeroCopy: data['capture_zero_copy'] as bool?,
      h264Profile: data['h264_profile_idc'] as int?,
      renderBackend: json['render_backend'] as String?,
      decodeMs: (json['decode_ms'] as num?)?.toDouble(),
      renderMs: (json['render_ms'] as num?)?.toDouble(),
      os: json['os'] as String? ?? '',
      appVersion: json['app_version'] as String? ?? '',
      storageFailed: json['storage_failed'] == true,
      savedCredentials: json['saved_credentials'] as bool?,
    );
  }

  final String? identity;
  final int generation;
  final int sourceWidth, sourceHeight;
  final String? route, transportEngine;
  final int? fecRecoveredShards;
  final double? rttMs, decodeFps;
  final double? receiveKbps;
  final String? videoCodec;
  final bool chroma444, chroma444Available;
  final bool? hardwareEncoding;
  final bool? captureZeroCopy;
  final int? h264Profile;
  final String? renderBackend;
  final double? decodeMs, renderMs;
  final String os, appVersion;
  final bool canInput, storageFailed, mediaInterrupted;
  final bool? savedCredentials;
  final String selected, notice;
  final List<DisplayChoice> displays;

  bool matches(DesktopInfo other) =>
      identity == other.identity &&
      generation == other.generation &&
      canInput == other.canInput &&
      mediaInterrupted == other.mediaInterrupted &&
      storageFailed == other.storageFailed &&
      savedCredentials == other.savedCredentials &&
      selected == other.selected &&
      notice == other.notice &&
      sourceWidth == other.sourceWidth &&
      sourceHeight == other.sourceHeight &&
      route == other.route &&
      transportEngine == other.transportEngine &&
      fecRecoveredShards == other.fecRecoveredShards &&
      rttMs == other.rttMs &&
      decodeFps == other.decodeFps &&
      receiveKbps == other.receiveKbps &&
      videoCodec == other.videoCodec &&
      chroma444 == other.chroma444 &&
      chroma444Available == other.chroma444Available &&
      hardwareEncoding == other.hardwareEncoding &&
      captureZeroCopy == other.captureZeroCopy &&
      h264Profile == other.h264Profile &&
      renderBackend == other.renderBackend &&
      decodeMs == other.decodeMs &&
      renderMs == other.renderMs &&
      os == other.os &&
      appVersion == other.appVersion &&
      listEquals(displays, other.displays);
}

final class DisplayChoice {
  const DisplayChoice(this.id, this.label);
  final String id, label;

  @override
  bool operator ==(Object other) =>
      other is DisplayChoice && id == other.id && label == other.label;

  @override
  int get hashCode => Object.hash(id, label);
}

final class RecentDevice {
  const RecentDevice({
    required this.endpoint,
    required this.address,
    required this.port,
    required this.label,
    required this.remembered,
    this.group = '',
    this.origin,
    this.connectedAt,
    this.identity,
  });
  factory RecentDevice.fromJson(Map json) => RecentDevice(
    endpoint: json['endpoint'] as String,
    address: json['address'] as String,
    port: json['port'] as int,
    label: json['label'] as String,
    remembered: json['remembered'] == true,
    group: json['group'] as String? ?? '',
    connectedAt: json['connected_at'] as int?,
    identity: json['identity'] as String?,
  );
  factory RecentDevice.fromDirectory(Map json) => RecentDevice(
    endpoint: "${json['device']} · ${json['origin']}",
    address: json['device'] as String,
    port: 0,
    label: json['label'] as String,
    remembered: json['remembered'] == true,
    group: json['group'] as String? ?? '',
    origin: json['origin'] as String,
    connectedAt: json['connected_at'] as int?,
    identity: json['identity'] as String?,
  );
  final String endpoint, address, label, group;
  final String? origin, identity;
  final int port;
  final int? connectedAt;
  final bool remembered;
}
