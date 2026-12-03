import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/desktop_version.dart';
import '../lan/host_controller.dart';
import '../lan/media_diagnostics.dart';
import '../preview/native_preview.dart';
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
    'app': 'NexDesk',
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

  void _notice(String message) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));

  @override
  Widget build(BuildContext context) => WorkspacePage(
    title: '问题反馈与诊断',
    subtitle: '导出本地诊断包，包含版本、连接结果及匿名画面恢复记录。',
    child: Align(
      alignment: Alignment.topLeft,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 680),
        child: WorkspaceCard(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                '反馈内容',
                style: Theme.of(context).textTheme.labelLarge
                    ?.copyWith(fontSize: 14),
              ),
              const SizedBox(height: 16),
              SizedBox(
                height: 132,
                child: TextField(
                  controller: _description,
                  maxLength: 4000,
                  minLines: null,
                  maxLines: null,
                  expands: true,
                  textAlignVertical: TextAlignVertical.top,
                  decoration: const InputDecoration(
                    hintText: '描述遇到的问题、网络环境（局域网/跨网中继）与复现步骤…',
                    counterText: '',
                  ),
                ),
              ),
              const SizedBox(height: 16),
              Wrap(
                spacing: 10,
                runSpacing: 8,
                children: [
                  OutlinedButton.icon(
                    onPressed: _working ? null : () => _collect(export: true),
                    icon: const Icon(Icons.description_outlined, size: 17),
                    label: const Text('导出本地诊断包'),
                  ),
                  FilledButton(
                    onPressed: _working ? null : () => _collect(export: false),
                    child: const Text('复制反馈摘要'),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    ),
  );
}
