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
      final decoded = snapshot['decoded_frame'];
      final events = info['recovery'];
      final fields = <String, Object?>{
        if (media case {'still_rgb': final bool available}) ...{
          'static_rgb_negotiated': available,
          'showing_static_rgb': media['color_conversion'] == 'RGB · 静止画面无损',
        },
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
