import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:isolate';

import 'package:ffi/ffi.dart';

import '../connection/video_quality.dart';
import 'native_json.dart';

enum CollaborationCapability {
  audio(1, '系统声音'),
  clipboard(2, '文本剪贴板'),
  fileRead(4, '浏览并下载文件'),
  fileWrite(8, '浏览并上传文件'),
  display(16, '修改分辨率'),
  text(32, '输入已提交文本');

  const CollaborationCapability(this.bit, this.label);
  final int bit;
  final String label;
}

typedef M3Connect = int Function(
  ffi.Pointer<ffi.Uint8>,
  int,
  int,
  ffi.Pointer<ffi.Uint8>,
  int,
  int,
  int,
);
typedef _Submit = int Function(int, ffi.Pointer<ffi.Uint8>, int);
typedef _SubmitNotify = int Function(
  int,
  ffi.Pointer<ffi.Uint8>,
  int,
  int,
  ffi.Pointer<NativePost>,
);
typedef _Reply = int Function(int, int, ffi.Pointer<ffi.Uint8>, int);
typedef _Info = int Function(int, ffi.Pointer<ffi.Uint8>, int);
typedef ToolbarState = ({int? grant, int volume});

interface class NativeCollaboration {
  NativeCollaboration._(ffi.DynamicLibrary lib)
    : _json = NativeJson.tryLoad(lib),
      connect = lib
          .lookupFunction<
            ffi.Uint64 Function(
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
              ffi.Uint16,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
              ffi.Uint32,
              ffi.Uint32,
            ),
            M3Connect
          >('nexdesk_m3_connect'),
      _submit = lib
          .lookupFunction<
            ffi.Uint64 Function(ffi.Uint64, ffi.Pointer<ffi.Uint8>, ffi.Size),
            _Submit
          >('nexdesk_m3_request'),
      _sizedReply = lib.providesSymbol('nexdesk_m3_poll_sized'),
      _reply = lib
          .lookupFunction<
            ffi.Size Function(
              ffi.Uint64,
              ffi.Uint64,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
            ),
            _Reply
          >(
            lib.providesSymbol('nexdesk_m3_poll_sized')
                ? 'nexdesk_m3_poll_sized'
                : 'nexdesk_m3_poll',
          ),
      _info = lib
          .lookupFunction<
            ffi.Size Function(ffi.Uint64, ffi.Pointer<ffi.Uint8>, ffi.Size),
            _Info
          >('nexdesk_m3_info'),
      _toolbar = lib.providesSymbol('nexdesk_m3_toolbar_state')
          ? lib.lookupFunction<
              ffi.Uint64 Function(ffi.Uint64),
              int Function(int)
            >('nexdesk_m3_toolbar_state')
          : null {
    _snapshot = _json?.open('nexdesk_m3_info_snapshot');
    _notify = lib.providesSymbol('nexdesk_m3_request_notify')
        ? lib.lookupFunction<
            ffi.Uint64 Function(
              ffi.Uint64,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
              ffi.Int64,
              ffi.Pointer<NativePost>,
            ),
            _SubmitNotify
          >('nexdesk_m3_request_notify')
        : null;
  }

  static NativeCollaboration? tryLoad(ffi.DynamicLibrary library) {
    try {
      return NativeCollaboration._(library);
    } on ArgumentError {
      return null;
    }
  }

  final M3Connect connect;
  final _Submit _submit;
  final _Reply _reply;
  final bool _sizedReply;
  final _Info _info;
  final NativeJson? _json;
  late final JsonOpen? _snapshot;
  late final _SubmitNotify? _notify;
  final int Function(int)? _toolbar;

  Map<String, Object?> inspect(int viewer) {
    final snapshot = _snapshot;
    if (snapshot != null) return _json?.read(snapshot(viewer)) ?? const {};
    return _read((output, length) => _info(viewer, output, length)) ?? const {};
  }

  ToolbarState toolbarState(int viewer) {
    if (_toolbar case final read?) {
      final packed = read(viewer);
      final grant = packed >> 8;
      return (grant: grant == 0 ? null : grant - 1, volume: packed & 0xff);
    }
    final state = inspect(viewer);
    final session = state['session'] as Map?;
    return (
      grant: session?['capabilities'] as int?,
      volume: state['volume'] as int? ?? 0,
    );
  }

  Future<Map<String, Object?>> request(
    int viewer,
    Map<String, Object?> request,
  ) async {
    final data = utf8.encode(jsonEncode(request));
    if (data.length > 12 * 1024) throw const CollaborationIssue('limit');
    final notify = _notify;
    final events = notify == null ? null : ReceivePort();
    final timer = Stopwatch()..start();
    final arena = Arena();
    try {
      final marker = using((inputArena) {
        final input = inputArena<ffi.Uint8>(data.length);
        input.asTypedList(data.length).setAll(0, data);
        if (notify == null || events == null) {
          return _submit(viewer, input, data.length);
        }
        return notify(
          viewer,
          input,
          data.length,
          events.sendPort.nativePort,
          ffi.NativeApi.postCObject.cast(),
        );
      });
      if (marker == 0) throw const CollaborationIssue('disconnected');
      const deadline = Duration(seconds: 10);
      var notified = false;
      var capacity = _sizedReply ? 4 * 1024 : 32 * 1024;
      var buffer = arena<ffi.Uint8>(capacity);
      while (timer.elapsed < deadline) {
        final length = _reply(viewer, marker, buffer, capacity);
        if (length > capacity) {
          if (length > 64 * 1024) throw const CollaborationIssue('limit');
          capacity = length;
          buffer = arena<ffi.Uint8>(capacity);
          continue;
        }
        if (length != 0) {
          final reply = decodeNativeJson(buffer, length);
          if (reply['error'] case final String code) {
            throw CollaborationIssue(code);
          }
          return reply;
        }
        if (events == null) {
          await Future<void>.delayed(const Duration(milliseconds: 45));
        } else {
          if (notified) throw const CollaborationIssue('disconnected');
          await events.first.timeout(
            deadline - timer.elapsed,
            onTimeout: () => throw const CollaborationIssue('timeout'),
          );
          notified = true;
        }
      }
      throw const CollaborationIssue('timeout');
    } finally {
      events?.close();
      arena.releaseAll();
    }
  }

  Future<Map<String, Object?>> remote(
    int viewer,
    String kind, {
    Map<String, Object?> fields = const {},
    bool remember = false,
  }) => request(viewer, {
    'operation': 'remote',
    'request': {'kind': kind, ...fields},
    if (remember) 'remember': true,
  });

  Future<VideoQuality> setQuality(int viewer, VideoQuality settings) async {
    Future<Map<String, Object?>> apply(VideoQuality quality) =>
        remote(viewer, 'quality', fields: {'quality': quality.toJson()});
    Map<String, Object?> response;
    try {
      response = await apply(settings);
    } on CollaborationIssue catch (error) {
      if (error.code != 'invalid' || settings.fps > 0 && settings.fps <= 60) {
        rethrow;
      }
      response = await apply(settings.withCaps(fps: 60));
    }
    final ok = response['ok'];
    final quality = ok is Map ? ok['quality'] : null;
    if (quality is! Map) throw const CollaborationIssue('invalid');
    return VideoQuality.fromJson({
      // Older peers omit true-color policy from their ACK. Retain the local
      // preference while the received media reports the actual chroma format.
      if (!quality.containsKey('chroma_444')) 'chroma_444': settings.chroma444,
      ...quality.cast<String, Object?>(),
    });
  }

  Map<String, Object?>? _read(int Function(ffi.Pointer<ffi.Uint8>, int) fill) =>
      using((arena) {
        const capacity = 32 * 1024;
        final bytes = arena<ffi.Uint8>(capacity);
        final size = fill(bytes, capacity);
        if (size == 0) return null;
        return decodeNativeJson(bytes, size);
      });
}

class CollaborationIssue implements Exception {
  const CollaborationIssue(this.code);
  final String code;
  bool get transient =>
      const {'busy', 'timeout', 'disconnected', 'unavailable'}.contains(code);

  String get message => switch (code) {
    'denied' => '本次会话没有授予该权限。',
    'unavailable' => '系统暂时无法完成此操作。',
    'invalid' => '输入无效，或文本超出会话限制。',
    'limit' => '所选内容超过单次操作的限制。',
    'missing' => '该文件或目录已不存在。',
    'changed' => '来源或目标已变化，请刷新后重试。',
    'busy' => '操作尚未就绪，请稍候。',
    'expired' => '确认已超时，请重新选择显示模式。',
    'disconnected' => '协作通道未连接。',
    'conflict' => '目标位置有不兼容的同名项目。',
    'canceled' => '已取消。',
    'full' => '目标磁盘空间不足。',
    'unsupported_destination' => '目标文件系统不支持当前重名处理方式，请选择其他接收目录。',
    'storage' => '本机无法保存设置。',
    'timeout' => '等待操作结果超时。',
    _ => '文件或会话操作失败。',
  };
}
