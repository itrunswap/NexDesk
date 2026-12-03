import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/video_quality.dart';
import '../session/session_display_controller.dart';
import 'file_panel.dart';
import 'media_diagnostics.dart';
import 'native_collaboration.dart';
import 'remote_surface.dart';

/// Actions use the session owner's context so closing a cascade cannot cancel a dialog.
class SessionToolActions {
  const SessionToolActions(this.context, this.session);
  final BuildContext context;
  final SessionDisplayController session;

  Future<void> _run(
    Future<void> Function(NativeCollaboration, int) work,
  ) async {
    final backend = session.collaboration;
    if (backend == null || !session.displayAvailable) return;
    session.release();
    try {
      await work(backend, session.viewer);
    } on CollaborationIssue catch (error) {
      _notice(error.message);
    } on PlatformException {
      _notice('系统无法完成此操作。');
    }
  }

  void _notice(String message) {
    if (context.mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));
    }
  }

  bool get hasFiles =>
      session.allows(CollaborationCapability.fileRead) ||
      session.allows(CollaborationCapability.fileWrite);
  bool get canType =>
      session.canControl &&
      session.allows(CollaborationCapability.text) &&
      session.preferences.enabled('unicode_input', defaultValue: true);

  Future<void> clipboard({required bool send}) => _run((backend, viewer) async {
    if (!session.allows(CollaborationCapability.clipboard)) return;
    if (send) {
      final data = await Clipboard.getData(Clipboard.kTextPlain);
      if (!context.mounted ||
          session.viewer != viewer ||
          !session.allows(CollaborationCapability.clipboard)) {
        return;
      }
      await backend.remote(
        viewer,
        'clipboard_write',
        fields: {'text': data?.text ?? ''},
      );
      _notice('文本已发送到被控端。');
    } else {
      final reply = await backend.remote(viewer, 'clipboard_read');
      await Clipboard.setData(
        ClipboardData(text: _map(reply['ok'])['text'] as String? ?? ''),
      );
      _notice('已复制被控端文本。');
    }
  });

  Future<void> text() => _run((backend, viewer) async {
    if (!canType) return;
    final generation = session.info.generation;
    final value = await showDialog<String>(
      context: context,
      builder: (_) => const _CommittedText(),
    );
    if (context.mounted &&
        value != null &&
        session.viewer == viewer &&
        session.info.generation == generation &&
        canType) {
      await backend.remote(
        viewer,
        'text',
        fields: {'generation': generation, 'text': value},
      );
    }
  });

  Future<void> audio() => _run((_, viewer) async {
    if (!session.allows(CollaborationCapability.audio)) return;
    var level = session.volume.toDouble();
    final result = await showDialog<int>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, update) => AlertDialog(
          title: const Text('远端音量'),
          content: Slider(
            value: level,
            max: 100,
            divisions: 20,
            label: '${level.round()}%',
            onChanged: (v) => update(() => level = v),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, 0),
              child: const Text('静音'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, level.round()),
              child: const Text('应用'),
            ),
          ],
        ),
      ),
    );
    if (context.mounted && result != null && viewer == session.viewer) {
      await session.setVolume(result);
    }
  });

  Future<void> files() => _run((backend, viewer) async {
    if (!hasFiles) return;
    final capabilities = CollaborationCapability.values
        .where(session.allows)
        .fold(0, (mask, item) => mask | item.bit);
    await showDialog<void>(
      context: context,
      builder: (_) => FilePanel(
        native: backend,
        viewer: viewer,
        capabilities: capabilities,
        initialDirectory: session.launch.settings.downloadRoot,
      ),
    );
  });

  Future<void> diagnostics() => _run(
    (backend, viewer) => showDialog<void>(
      context: context,
      builder: (_) => _Diagnostics(
        native: backend,
        viewer: viewer,
        measurements: session.measurements,
      ),
    ),
  );
  Future<void> requestControl() => _run((backend, viewer) async {
    await backend.request(viewer, {'operation': 'request_control'});
  });
}

class SessionTools extends StatelessWidget {
  const SessionTools({
    super.key,
    required this.session,
    required this.canInput,
  });
  final SessionDisplayController session;
  final bool canInput;
  @override
  Widget build(BuildContext context) {
    final tools = SessionToolActions(context, session);
    return Wrap(
      spacing: 6,
      runSpacing: 4,
      children: [
        if (session.allows(CollaborationCapability.audio))
          TextButton.icon(
            onPressed: tools.audio,
            icon: const Icon(Icons.volume_up),
            label: const Text('音量'),
          ),
        if (session.allows(CollaborationCapability.clipboard))
          PopupMenuButton<bool>(
            tooltip: '文本剪贴板',
            icon: const Icon(Icons.content_paste),
            onSelected: (send) => tools.clipboard(send: send),
            itemBuilder: (_) => const [
              PopupMenuItem(value: true, child: Text('发送本机剪贴板文本')),
              PopupMenuItem(value: false, child: Text('取回远端剪贴板文本')),
            ],
          ),
        if (tools.canType && canInput)
          TextButton(onPressed: tools.text, child: const Text('输入文本')),
        if (!session.info.canInput)
          TextButton(
            onPressed: tools.requestControl,
            child: const Text('申请控制'),
          ),
        if (tools.hasFiles)
          TextButton.icon(
            onPressed: tools.files,
            icon: const Icon(Icons.folder_outlined),
            label: const Text('文件'),
          ),
        IconButton(
          tooltip: '连接与媒体统计',
          icon: const Icon(Icons.monitor_heart_outlined),
          onPressed: tools.diagnostics,
        ),
      ],
    );
  }
}

class _CommittedText extends StatefulWidget {
  const _CommittedText();
  @override
  State<_CommittedText> createState() => _CommittedTextState();
}

class _CommittedTextState extends State<_CommittedText> {
  final _text = TextEditingController();
  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('输入文本'),
    content: TextField(
      autofocus: true,
      controller: _text,
      maxLength: 1200,
      minLines: 3,
      maxLines: 8,
      decoration: const InputDecoration(labelText: '发送给被控端当前输入位置'),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      FilledButton(
        onPressed: () => Navigator.pop(context, _text.text),
        child: const Text('发送'),
      ),
    ],
  );
}

class _Diagnostics extends StatefulWidget {
  const _Diagnostics({
    required this.native,
    required this.viewer,
    required this.measurements,
  });
  final NativeCollaboration native;
  final int viewer;
  final SurfaceMeasurements measurements;

  @override
  State<_Diagnostics> createState() => _DiagnosticsState();
}

class _DiagnosticsState extends State<_Diagnostics> {
  Timer? _clock;
  bool _loading = false;
  final _senderAge = Stopwatch();
  final _quantizer = VideoQuantizer();
  double? _qp;
  Map<String, Object?> _sent = const {}, _local = const {};

  @override
  void initState() {
    super.initState();
    unawaited(_refresh());
    _clock = Timer.periodic(const Duration(seconds: 2), (_) => _refresh());
  }

  Future<void> _refresh() async {
    setState(() => _local = widget.native.inspect(widget.viewer));
    if (_loading) return;
    _loading = true;
    try {
      final reply = await widget.native.remote(widget.viewer, 'diagnostics');
      if (mounted) {
        setState(() {
          _sent = _map(reply['ok']);
          _qp = _quantizer.sample(_map(_sent['media']));
          _senderAge
            ..reset()
            ..start();
        });
      }
    } on CollaborationIssue {
      // Keep the last remote sample, with its age. Local readings keep advancing.
    } finally {
      _loading = false;
    }
  }

  @override
  void dispose() {
    _clock?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final info = _map(_local['session']);
    final received = _map(info['media']);
    final sender = _map(_sent['media']);
    final ice = _map(received['ice']);
    final audio = _map(_sent['audio']);
    final sound = _map(info['sound']);
    final quality = _map(info['quality']);
    final configured = VideoQuality.fromJson(quality);
    final decoded = _map(_local['decoded_frame']);
    final geometry = widget.measurements.latest;
    final bitrate = sender['target_bitrate_bps'];
    final reason =
        encodingLimit(sender['limitation']) ??
        (sender['limitation'] == 'none' ? '未触发' : '等待统计');
    final recovery = (info['recovery'] as List? ?? const [])
        .whereType<Map>()
        .toList();
    final preferred = sender['requested_codec'] as String?;
    final negotiated = sender['negotiated_codec'] as String?;
    return AlertDialog(
      title: const Text('连接与媒体统计'),
      scrollable: true,
      content: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (_senderAge.isRunning && _senderAge.elapsed.inSeconds >= 4)
            Text('上次收到被控端统计距今 ${_senderAge.elapsed.inSeconds} 秒'),
          Text('远端采集  ${_size(sender['source_size'])}'),
          Text('送入编码  ${_size(sender['capture_size'])}'),
          Text('实际发送  ${_size(sender['frame_size'])}'),
          if (sender['text_detail'] case final bool enhanced)
            Text('采集帧文字增强  ${enhanced ? '已启用' : '已关闭'}'),
          Text('本机解码  ${_size(decoded)}'),
          if (geometry != null) ...[
            Text('本地视口  ${mediaDimensions(geometry.viewport)} 物理像素'),
            Text(
              '本地绘制  ${mediaDimensions(geometry.drawn)} · ${(geometry.scale * 100).toStringAsFixed(1)}%',
            ),
            Text(
              '屏幕倍率  ${geometry.dpr} · ${geometry.filter == FilterQuality.none ? '像素对齐' : '重采样'}',
            ),
          ],
          if (quality.isNotEmpty) ...[
            Text(
              '传输上限  ${configured.resolution.label} · ${configured.fps == 0 ? '自动帧率' : '${configured.fps} FPS'}',
            ),
            if (configured.maxMbps case final int maxMbps)
              Text('码率上限  $maxMbps Mbps'),
          ],
          if (sender['prepare_ms'] case final num prepare)
            Text('最近一帧转换与缩放  ${_number(prepare)} ms'),
          if (sender['submit_ms'] case final num submit)
            Text('提交给媒体引擎  ${_number(submit)} ms'),
          if (sender['bitrate_ceiling_bps'] case final num cap)
            Text('生效码率上限  ${_number(cap / 1000000)} Mbps'),
          Text('编码限制  $reason'),
          if (_qp case final qp?) Text('最近采样平均 QP  ${qp.toStringAsFixed(1)}'),
          if (received['still_rgb'] case final bool enabled)
            Text(
              '静帧无损  ${enabled ? (received['color_conversion'] == 'RGB · 静止画面无损' ? '正在显示原始 RGB' : '已协商，当前显示视频') : '本次连接未协商'}',
            ),
          const SizedBox(height: 12),
          Text(
            '网络  ${ice.isEmpty
                ? '等待统计'
                : ice['relayed'] == true
                ? 'TURN 中继'
                : '点对点直连'}',
          ),
          const Text('会话加密  DTLS / SRTP'),
          if (ice['protocol'] case final String protocol)
            Text('ICE 候选协议  ${protocol.toUpperCase()}'),
          if (ice['relayed'] == true) ...[
            Text('主控端到 TURN  ${turnTransport(ice)}'),
            Text('被控端到 TURN  ${turnTransport(sender['ice'])}'),
          ],
          Text('网络 RTT  ${_number(ice['rtt_ms'])} ms'),
          Text(
            '接收  ${_number(info['frames_per_second'])} FPS · ${_number(info['kilobits_per_second'])} kbit/s',
          ),
          if (bitrate is num) Text('发送目标  ${_number(bitrate / 1000000)} Mbps'),
          const SizedBox(height: 12),
          if (negotiated != null)
            Text(
              preferred == null || negotiated == preferred
                  ? '视频格式  ${negotiated.toUpperCase()}'
                  : '视频格式  ${negotiated.toUpperCase()} · 对端偏好 ${preferred.toUpperCase()}',
            )
          else if (received['video_codec'] case final String codec)
            Text('视频格式  ${codec.split('/').last.toUpperCase()}'),
          Text('编码  ${sender['codec_implementation'] ?? '—'}'),
          Text('解码  ${received['codec_implementation'] ?? '—'}'),
          if (received['color_conversion'] case final String color)
            Text('解码帧颜色  $color'),
          Text(
            '平均编解码耗时  ${_number(sender['average_codec_ms'])} / ${_number(received['average_codec_ms'])} ms',
          ),
          Text(
            '丢帧  ${received['dropped_frames'] ?? '—'} · 丢包  ${received['lost_packets'] ?? '—'}',
          ),
          Text('平均抖动缓冲  ${_number(received['average_jitter_ms'])} ms'),
          if (recovery.length > 1) ...[
            const Divider(),
            const Text('近期连接事件（距会话启动）'),
            for (final event in recovery.reversed.take(6))
              if (event['at_ms'] case final num at)
                Text(
                  '${(at / 1000).toStringAsFixed(1)} s  ${recoveryStageLabels[event['stage']] ?? '连接状态变化'}',
                ),
          ],
          if (received['retransmitted_packets'] case final num packets)
            Text('收到的视频重传包  $packets'),
          Text(
            '系统声音  ${audio['available'] == true ? '采集中' : '未采集'} · 解码 ${sound['decoded'] ?? 0} 帧',
          ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('关闭'),
        ),
      ],
    );
  }
}

String _size(Object? value) => mediaDimensions(mediaFrameSize(value));

Map<String, Object?> _map(Object? value) =>
    value is Map ? value.cast<String, Object?>() : const {};
String _number(Object? item) => item is num ? item.toStringAsFixed(1) : '—';
