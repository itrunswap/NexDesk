import 'package:flutter/material.dart';

import 'session_display_controller.dart';

/// Uses the session's existing receiver samples. Rates describe received video,
/// and latency is the selected connection's round-trip time.
class SessionMediaStatus extends StatelessWidget {
  const SessionMediaStatus({super.key, required this.session});
  final SessionDisplayController session;

  @override
  Widget build(BuildContext context) {
    final info = session.info;
    final video = switch (info.videoCodec?.toLowerCase()) {
      'video/h264' => switch (info.h264Profile) {
        100 => 'H.264 High',
        77 => 'H.264 Main',
        66 => 'H.264 Baseline',
        _ => 'H.264',
      },
      'video/h265' => 'HEVC',
      'video/vp8' => 'VP8',
      'video/vp9' => 'VP9',
      'video/av1' => 'AV1',
      _ => null,
    };
    final text = [
      if (video != null)
        switch (info.hardwareEncoding) {
          true => '$video 硬编',
          false => '$video 软编',
          null => video,
        },
      if (session.frames.width > 0 && session.frames.height > 0)
        '${session.frames.width}×${session.frames.height}',
      if (info.decodeFps case final fps? when fps.isFinite)
        '${fps.round()} fps',
      if (info.receiveKbps case final kbps? when kbps.isFinite)
        '${(kbps / 1000).toStringAsFixed(1)} Mbps',
      if (info.rttMs case final rtt? when rtt.isFinite) '${rtt.round()} ms',
      switch (info.route) {
        'direct' => '直连',
        'relay' => '中继',
        _ => '等待连接统计',
      },
      if (info.captureZeroCopy == true) '采集零拷贝',
      if (info.renderBackend == 'gpu_upload') 'GPU 渲染（上传）',
      if (info.renderBackend == 'gpu_native') 'GPU 纹理直出',
      if (info.decodeMs case final ms? when ms.isFinite)
        '解码 ${ms.toStringAsFixed(1)} ms',
      if (info.renderMs case final ms? when ms.isFinite)
        '渲染 ${ms.toStringAsFixed(1)} ms',
    ].join(' · ');
    final theme = Theme.of(context);
    return Tooltip(
      message: text,
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: theme.colorScheme.surface,
          border: Border.all(color: theme.colorScheme.outlineVariant),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          child: Text(
            text,
            style: theme.textTheme.labelSmall,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
        ),
      ),
    );
  }
}
