import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/desktop_version.dart';
import '../lan/host_controller.dart';
import '../lan/media_diagnostics.dart';
import '../preview/native_preview.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import '../ui/workspace_widgets.dart';

Map<String, Object?> sanitizedDesktopDiagnostics({
  required String platform,
  required String? version,
  required bool receiverReady,
  required String? directoryStatus,
  required Object? history,
  String? receiverExitStatus,
  Iterable<SessionMediaReport> media = const [],
}) {
  const allowedOutcomes = {
    'connected',
    'ended',
    'declined',
    'unreachable',
    'credentials',
    'identity',
    'transport',
    'revoked',
    'busy',
    'device_offline',
    'directory_unavailable',
    'relay_unavailable',
    'device_authorization_unavailable',
    'protocol_upgrade',
  };
  return {
    'app': 'Twinsill',
    if (version != null &&
        RegExp(r'^v?[0-9]+\.[0-9]+\.[0-9]+(?:[-+.][a-zA-Z0-9.-]+)?$')
            .hasMatch(version))
      'release': version,
    'platform': const {'windows', 'macos', 'linux'}.contains(platform)
        ? platform
        : 'unknown',
    'local_receiver': receiverReady ? 'ready' : 'unavailable',
    if (receiverExitStatus != null &&
        RegExp(r'^0x[0-9A-F]{8}$').hasMatch(receiverExitStatus))
      'receiver_exit_status': receiverExitStatus,
    'directory': switch (directoryStatus) {
      'online' || 'offline' || 'connecting' || 'revoked' => directoryStatus,
      _ => 'unconfigured',
    },
    'session_events': [
      if (history is List)
        for (final event in history.whereType<Map>().take(128))
          if (const {'incoming', 'outgoing'}.contains(event['direction']) &&
              const {'id', 'lan'}.contains(event['mode']) &&
              allowedOutcomes.contains(event['outcome']))
            {
              'direction': event['direction'],
              'mode': event['mode'],
              'outcome': event['outcome'],
              if (event['time'] case final int timestamp when timestamp > 0)
                'time': timestamp,
            },
    ],
    if (media.isNotEmpty)
      'media_sessions': media.map((report) => report.toJson()).toList(),
  };
}

class FeedbackPage extends StatefulWidget {
  const FeedbackPage({super.key, required this.host, this.mediaReports});

  final HostController? host;
  final Iterable<SessionMediaReport> Function()? mediaReports;

  @override
  State<FeedbackPage> createState() => _FeedbackPageState();
}

class _FeedbackPageState extends State<FeedbackPage> {
  final _description = TextEditingController();
  bool _working = false;
  late final _events = _readEvents();

  @override
  void dispose() {
    _description.dispose();
    super.dispose();
  }

  Future<String> _diagnostics() async {
    final host = widget.host;
    final history = await host?.native.local({'operation': 'session_history'});
    return const JsonEncoder.withIndent('  ').convert(
      sanitizedDesktopDiagnostics(
        platform: Platform.operatingSystem,
        version: await loadDesktopVersion(),
        receiverReady:
            host?.endpoint != null || host?.directoryStatus == 'online',
        directoryStatus: host?.directoryStatus,
        receiverExitStatus: host?.receiverExitStatus,
        history: history,
        media: widget.mediaReports?.call().toList() ?? const [],
      ),
    );
  }

  Future<void> _collect({required bool export}) async {
    if (_working) return;
    setState(() => _working = true);
    try {
      final diagnostic = await _diagnostics();
      if (!mounted) return;
      if (!export) {
        final text = _description.text.trim();
        await Clipboard.setData(
          ClipboardData(
            text: text.isEmpty ? diagnostic : '$text\n\n$diagnostic',
          ),
        );
        if (mounted) _notice('已复制反馈与诊断摘要。');
        return;
      }
      final directory = await NativePreview.selectDirectory();
      if (directory == null || directory.isEmpty || !mounted) return;
      final filename =
          'nexdesk-diag-${DateTime.now().microsecondsSinceEpoch}.json';
      final file = File('$directory${Platform.pathSeparator}$filename');
      await file.create(exclusive: true);
      await file.writeAsString('$diagnostic\n', flush: true);
      if (mounted) _notice('已导出 $filename');
    } on Exception {
      if (mounted) _notice(export ? '无法导出诊断包。请检查目录权限。' : '无法复制诊断摘要。');
    } on StateError {
      if (mounted) _notice('无法读取本机会话诊断。');
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  void _notice(String message) => NdToastOverlay.show(context, message);

  Future<List<Map<String, Object?>>> _readEvents() async {
    final host = widget.host;
    if (host == null) return const [];
    final safe = sanitizedDesktopDiagnostics(
      platform: Platform.operatingSystem,
      version: null,
      receiverReady: false,
      directoryStatus: null,
      history: await host.native.local({'operation': 'session_history'}),
    );
    return (safe['session_events'] as List).cast<Map<String, Object?>>();
  }

  @override
  Widget build(BuildContext context) {
    final latest = widget.mediaReports?.call().lastOrNull?.toJson() ?? const {};
    final receiver = widget.host;
    final ready =
        receiver?.endpoint != null || receiver?.directoryStatus == 'online';
    final route = switch (latest['route']) {
      'relay' => '中继',
      'direct' => '直连',
      _ => '等待连接统计',
    };
    final engine = switch (latest['transport_engine']) {
      'native-udp-v1' => 'Native UDP',
      'webrtc' => 'WebRTC',
      _ => '暂无样本',
    };
    final rendering = switch (latest['render_backend']) {
      'gpu_native' => 'GPU 纹理直出',
      'gpu_upload' => 'GPU 渲染上传',
      'cpu' => 'CPU 渲染',
      _ => '暂无样本',
    };
    final directory = switch (receiver?.directoryStatus) {
      'online' => '目录在线',
      'offline' => '目录离线',
      'connecting' => '正在连接目录',
      'revoked' => '目录授权已撤销',
      _ => '目录未配置',
    };
    return WorkspacePage(
      title: '问题反馈与诊断',
      actions: NdButton(
        variant: NdButtonVariant.accent,
        onPressed: _working ? null : () => _collect(export: true),
        icon: Icons.description_outlined,
        child: const Text('导出本地诊断包'),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.lg,
        children: [
          LayoutBuilder(
            builder: (_, box) {
              final width = box.maxWidth >= 618
                  ? (box.maxWidth - 2 * NdSpace.md) / 3
                  : box.maxWidth;
              return Wrap(
                spacing: NdSpace.md,
                runSpacing: NdSpace.md,
                children: [
                  SizedBox(width: width, child: _Metric('传输引擎', engine, route)),
                  SizedBox(
                    width: width,
                    child: _Metric(
                      '硬件媒体管线',
                      rendering,
                      latest['chroma_444'] == true
                          ? 'HEVC 4:4:4'
                          : '解码 ${_duration(latest['decode_ms'])} · 渲染 ${_duration(latest['render_ms'])}',
                    ),
                  ),
                  SizedBox(
                    width: width,
                    child: _Metric(
                      '目录与接收',
                      directory,
                      ready ? '本机接收已就绪' : '本机接收未就绪',
                    ),
                  ),
                ],
              );
            },
          ),
          NdSectionCard(
            title: '脱敏会话事件',
            child: FutureBuilder(
              future: _events,
              builder: (context, snapshot) {
                if (snapshot.hasError) return const Text('无法读取本机会话诊断。');
                final events = snapshot.data;
                if (events == null) return const NdProgress();
                if (events.isEmpty) return const Text('暂无会话事件。');
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  spacing: NdSpace.xs,
                  children: [
                    for (final event in events.take(12))
                      SelectableText(
                        _eventLine(event),
                        style: NdTextStyle.caption.merge(NdTextStyle.mono),
                      ),
                  ],
                );
              },
            ),
          ),
          NdSectionCard(
            title: '反馈内容',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: NdSpace.md,
              children: [
                NdInput(
                  controller: _description,
                  lines: 5,
                  inputFormatters: [LengthLimitingTextInputFormatter(4000)],
                  hint: '描述遇到的问题、网络环境和复现步骤',
                ),
                Align(
                  alignment: Alignment.centerRight,
                  child: NdButton(
                    onPressed: _working ? null : () => _collect(export: false),
                    icon: Icons.copy_outlined,
                    child: const Text('复制反馈摘要'),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  static String _duration(Object? value) =>
      value is num ? '${value.toStringAsFixed(1)} ms' : '—';

  static String _eventLine(Map<String, Object?> event) {
    final timestamp = event['time'];
    final time = timestamp is int && timestamp < 8640000000000
        ? DateTime.fromMillisecondsSinceEpoch(timestamp * 1000)
              .toLocal()
              .toString()
              .split('.')
              .first
        : '—';
    final direction = event['direction'] == 'incoming' ? '来访' : '发起';
    final mode = event['mode'] == 'id' ? '设备 ID' : 'LAN';
    return '$time  $direction  $mode  ${event['outcome']}';
  }
}

class _Metric extends StatelessWidget {
  const _Metric(this.title, this.value, this.detail);
  final String title, value, detail;

  @override
  Widget build(BuildContext context) => NdCard(
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: NdSpace.xs,
      children: [
        Text(
          title,
          style: NdTextStyle.caption.copyWith(color: context.nd.textSecondary),
        ),
        Text(value, style: NdTextStyle.title.copyWith(color: context.nd.text)),
        Text(detail, style: NdTextStyle.caption.merge(NdTextStyle.tnum)),
      ],
    ),
  );
}
