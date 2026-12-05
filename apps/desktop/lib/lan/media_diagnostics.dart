import 'dart:ui';

import 'remote_surface.dart' show SurfaceGeometry;

Size mediaFrameSize(Object? value) {
  if (value case {'width': final num width, 'height': final num height}
      when width > 0 && height > 0) {
    return Size(width.toDouble(), height.toDouble());
  }
  return Size.zero;
}

String mediaDimensions(Size size) =>
    size.isEmpty ? '—' : '${size.width.round()} × ${size.height.round()}';

String? encodingLimit(Object? reason) => switch (reason) {
  'bandwidth' => '网络带宽',
  'cpu' => '编码负载',
  'other' => '媒体引擎限制',
  _ => null,
};

String turnTransport(Object? candidate) => switch (candidate) {
  {'relay_protocol': final String value} when _turnProtocols.contains(value) =>
    value.toUpperCase(),
  {'local_relay': false} => '此端直连',
  _ => '未上报',
};

const _turnProtocols = {'tcp', 'tls', 'udp'};
const _transportEngines = {'native-udp-v1', 'webrtc'};

String? mediaTransportEngine(Object? media, Object? reported) =>
    switch (media) {
      {'transport_engine': final String value}
          when _transportEngines.contains(value) =>
        value,
      _ =>
        reported is String && _transportEngines.contains(reported)
            ? reported
            : null,
    };

const _nativeFallbackLabels = {
  'remote_unsupported': '被控端不支持此会话使用 Native UDP',
  'local_gather_failed': '本机收集 UDP 候选失败',
  'local_gather_timeout': '本机收集 UDP 候选超时',
  'remote_gather_failed': '被控端收集 UDP 候选失败',
  'no_remote_candidates': '被控端没有可用的 UDP 候选',
  'no_common_codec': '两端没有兼容的原生编解码格式',
  'ice_timeout': 'ICE 建连超时',
  'ice_failed': 'ICE 建连失败',
  'first_frame_timeout': '等待首帧超时',
  'native_startup_failed': '原生媒体启动失败',
  'native_link_lost': '原生连接中断后重新连接',
};

String? nativeFallbackLabel(Object? code) => _nativeFallbackLabels[code];

/// WebRTC exposes a cumulative QP sum. Only compare samples from the same
/// codec with advancing frame counters; zero-frame intervals have no QP.
class VideoQuantizer {
  ({String codec, int frames, int sum})? _previous;

  double? sample(Map<String, Object?> media) {
    final before = _previous;
    if (media
        case {
          'video_codec': final String codec,
          'video_frames': final int frames,
          'qp_sum': final int sum,
        }
        when frames >= 0 && sum >= 0) {
      _previous = (codec: codec, frames: frames, sum: sum);
      if (before != null &&
          before.codec == codec &&
          frames > before.frames &&
          sum >= before.sum) {
        return (sum - before.sum) / (frames - before.frames);
      }
    } else {
      _previous = null;
    }
    return null;
  }
}

const recoveryStageLabels = {
  'first_frame': '收到连接首帧',
  'media_stalled': '画面暂停更新，等待原连接恢复',
  'ice_interrupted': 'ICE 暂时失联',
  'media_resumed': '原连接恢复画面',
  'source_idle': '被控端在线，编码帧数保持不变',
  'channel_closed': '控制通道已关闭',
  'track_ended': '视频轨道已结束',
  'peer_failed': '媒体连接已关闭或失败',
  'timeout': '等待原连接恢复超时',
  'reconnecting': '开始重新连接',
};

/// Construct an export from known fields only. Native inspection also contains
/// identities and file-transfer details and must never be retained verbatim.
final class SessionMediaReport {
  const SessionMediaReport._(this._fields);
  final Map<String, Object?> _fields;
  Map<String, Object?> toJson() => _fields;

  static SessionMediaReport? fromNative(
    Object? snapshot, {
    required bool ended,
    SurfaceGeometry? geometry,
  }) {
    if (snapshot is! Map) return null;
    if (snapshot['session'] case final Map info) {
      final media = info['media'];
      final ice = media is Map ? media['ice'] : null;
      final engine = mediaTransportEngine(media, snapshot['transport_engine']);
      final fallback = snapshot['native_fallback_reason'];
      final decoded = snapshot['decoded_frame'];
      final events = info['recovery'];
      final fields = <String, Object?>{
        if (media case {'still_rgb': final bool available}) ...{
          'static_rgb_negotiated': available,
          'showing_static_rgb': media['color_conversion'] == 'RGB · 静止画面无损',
        },
        if (media case {'chroma_444': true}) 'chroma_444': true,
        if (media case {'decode_ms': final num ms}
            when ms.isFinite && ms > 0 && ms <= 1000)
          'decode_ms': ms,
        if (media case {'render_ms': final num ms}
            when ms.isFinite && ms > 0 && ms <= 1000)
          'render_ms': ms,
        if (snapshot['render_backend'] case final String path
            when const {'cpu', 'gpu_upload', 'gpu_native'}.contains(path))
          'render_backend': path,
        if (geometry != null) ...{
          'drawn_frame': {
            'width': geometry.drawn.width.round(),
            'height': geometry.drawn.height.round(),
          },
          'physical_scale': geometry.scale,
          'device_pixel_ratio': geometry.dpr,
        },
        if (ice case {'relayed': final bool relay})
          'route': relay ? 'relay' : 'direct',
        'transport_engine': ?engine,
        if (engine == 'webrtc' && nativeFallbackLabel(fallback) != null)
          'native_fallback_reason': fallback,
        if (media case {'loss_rate_permille': final int loss}
            when loss >= 0 && loss <= 1000)
          'loss_rate_permille': loss,
        if (media case {'fec_recovered_shards': final int count}
            when count >= 0)
          'fec_recovered_shards': count,
        if (ice case {'relay_protocol': final String protocol}
            when _turnProtocols.contains(protocol))
          'local_turn': protocol,
        if (ice case {'rtt_ms': final num ms}
            when ms.isFinite && ms >= 0 && ms <= 60000)
          'rtt_ms': ms,
        if (decoded case {'width': final int w, 'height': final int h}
            when w > 0 && h > 0 && w <= 32768 && h <= 32768)
          'decoded_frame': {'width': w, 'height': h},
        if (info['frames_per_second'] case final num fps
            when fps.isFinite && fps >= 0 && fps <= 1000)
          'decode_fps': fps,
        if (info['kilobits_per_second'] case final num kbps
            when kbps.isFinite && kbps >= 0 && kbps <= 1000000)
          'receive_kbps': kbps,
      };
      if (events is List) {
        final safe = [
          for (final item in events.reversed.take(32))
            if (item case {'at_ms': final int at, 'stage': final String stage}
                when at >= 0 && recoveryStageLabels.containsKey(stage))
              {'at_ms': at, 'stage': stage},
        ];
        if (safe.isNotEmpty) fields['events'] = safe.reversed.toList();
      }
      if (fields.isNotEmpty) {
        return SessionMediaReport._({'ended': ended, ...fields});
      }
    }
    return null;
  }
}
