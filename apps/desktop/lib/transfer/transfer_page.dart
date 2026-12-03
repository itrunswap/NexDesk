import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_collaboration.dart';
import '../preview/native_preview.dart';
import '../ui/nexdesk_theme.dart';
import '../ui/workspace_widgets.dart';
import '../wall/wall_controller.dart';
import '../wall/wall_session.dart';
import '../wall/wall_session_actions.dart';
import 'bulk_transfer_queue.dart';

const _dropRadius = 14.0;

class TransferPage extends StatefulWidget {
  const TransferPage({
    super.key,
    required this.wall,
    required this.queue,
    this.preferredViewer,
    this.downloadRoot,
  });

  final WallController wall;
  final BulkTransferQueue queue;
  final int? preferredViewer;
  final String? downloadRoot;

  @override
  State<TransferPage> createState() => _TransferPageState();
}

class _TransferPageState extends State<TransferPage> {
  bool _choosing = false;
  bool _picking = false;

  @override
  void initState() {
    super.initState();
    unawaited(_enableDrop());
  }

  Future<void> _enableDrop() async {
    try {
      await NativePreview.watchDroppedFiles(
        (paths) => unawaited(_review(paths)),
      );
    } on PlatformException {
      if (mounted) _notice('拖放不可用，可以点击选择文件。');
    } on MissingPluginException {
      // Older runners still open the queue and show its current state.
    }
  }

  @override
  void dispose() {
    unawaited(
      NativePreview.watchDroppedFiles(null)
          .onError<PlatformException>((_, _) {})
          .onError<MissingPluginException>((_, _) {}),
    );
    super.dispose();
  }

  List<WallSession> get _eligible => widget.wall.sessions
      .where(
        (session) =>
            session.ready &&
            (session.collaboration?.toolbarState(session.viewer).grant ?? 0) &
                    CollaborationCapability.fileWrite.bit !=
                0,
      )
      .toList(growable: false);

  void _notice(String message) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));

  Future<void> _choose() async {
    if (_choosing || _picking) return;
    _picking = true;
    try {
      final paths = await NativePreview.selectFiles();
      if (mounted) await _review(paths);
    } on PlatformException {
      if (mounted) _notice('无法打开文件选择器。');
    } on MissingPluginException {
      if (mounted) _notice('当前构建缺少文件选择功能。');
    } finally {
      _picking = false;
    }
  }

  Future<void> _review(List<String> paths) async {
    if (!mounted || _choosing || paths.isEmpty) return;
    final files = paths.toSet();
    if (files.length > BulkTransferQueue.maxFiles) {
      _notice('每次最多选择 ${BulkTransferQueue.maxFiles} 个项目。');
      return;
    }
    final sessions = _eligible;
    if (sessions.isEmpty) {
      _notice('请先连接设备并获得上传权限。');
      return;
    }
    _choosing = true;
    final preferred = widget.preferredViewer;
    final selection = {
      for (final session in sessions)
        if (preferred == null || preferred == session.viewer) session.viewer,
    };
    try {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => StatefulBuilder(
          builder: (context, update) => AlertDialog(
            title: Text('发送 ${files.length} 个项目'),
            content: SizedBox(
              width: 370,
              child: SingleChildScrollView(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    const Text('选择接收设备。文件将保存到对方的共享目录，同名文件保留两份。'),
                    for (final session in sessions)
                      CheckboxListTile(
                        contentPadding: EdgeInsets.zero,
                        value: selection.contains(session.viewer),
                        title: Text(
                          session.label,
                          overflow: TextOverflow.ellipsis,
                        ),
                        onChanged: (value) => update(() {
                          if (value == true) {
                            selection.add(session.viewer);
                          } else {
                            selection.remove(session.viewer);
                          }
                        }),
                      ),
                  ],
                ),
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: const Text('取消'),
              ),
              FilledButton(
                onPressed: selection.isEmpty
                    ? null
                    : () => Navigator.pop(context, true),
                child: Text('发送至 ${selection.length} 台设备'),
              ),
            ],
          ),
        ),
      );
      if (!mounted || confirmed != true) return;
      final targets = [
        for (final session in _eligible)
          if (selection.contains(session.viewer))
            (viewer: session.viewer, label: session.label),
      ];
      if (targets.isEmpty) {
        _notice('已选设备离线或收回了上传权限。');
        return;
      }
      widget.queue.enqueue(files, targets);
    } on CollaborationIssue catch (issue) {
      if (mounted) _notice(issue.message);
    } finally {
      _choosing = false;
    }
  }

  Future<void> _openFolder() async {
    final path = widget.downloadRoot;
    if (path == null || path.isEmpty) {
      _notice('请在设置中选择接收文件夹。');
      return;
    }
    try {
      final command = Platform.isWindows
          ? 'explorer.exe'
          : Platform.isMacOS
          ? '/usr/bin/open'
          : 'xdg-open';
      if (await Directory(path).exists()) {
        await Process.start(command, [path], mode: ProcessStartMode.detached);
        return;
      }
    } on IOException {
      // Show one message for inaccessible directories and missing launchers.
    }
    if (mounted) _notice('无法打开接收文件夹。');
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.queue,
    builder: _buildPage,
    child: _DeviceFileButtons(wall: widget.wall),
  );

  Widget _buildPage(BuildContext context, Widget? fileButtons) {
    final queue = widget.queue;
    final colors = Theme.of(context).colorScheme;
    final groups = <TransferTarget, List<BulkTransfer>>{};
    for (final job in queue.jobs) {
      (groups[job.target] ??= []).add(job);
    }
    return WorkspacePage(
      title: '传输',
      subtitle: '把文件拖进来，发送到已授权的设备',
      actions: Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          OutlinedButton.icon(
            onPressed: _openFolder,
            icon: const Icon(Icons.folder_outlined, size: 17),
            label: const Text('打开接收文件夹'),
          ),
          OutlinedButton.icon(
            onPressed: queue.jobs.any((job) => job.terminal)
                ? queue.clearFinished
                : null,
            icon: const Icon(Icons.delete_outline, size: 17),
            label: const Text('清空已完成'),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          CustomPaint(
            foregroundPainter: _DropBorder(colors.outline),
            child: OutlinedButton(
              onPressed: queue.available ? _choose : null,
              style: OutlinedButton.styleFrom(
                backgroundColor: colors.surface,
                disabledBackgroundColor: colors.surface,
                side: BorderSide.none,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(_dropRadius),
                ),
                padding: const EdgeInsets.symmetric(vertical: 44),
              ),
              child: Column(
                spacing: 7,
                children: [
                  CircleAvatar(
                    backgroundColor: colors.primaryContainer,
                    child: const Icon(Icons.file_upload_outlined),
                  ),
                  Text('拖文件到这里', style: Theme.of(context).textTheme.titleSmall),
                  const Text('或点击选择文件'),
                ],
              ),
            ),
          ),
          ?fileButtons,
          for (final MapEntry(key: target, value: jobs) in groups.entries) ...[
            const SizedBox(height: 15),
            WorkspaceCard(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(
                    target.label,
                    style: Theme.of(context).textTheme.titleSmall,
                  ),
                  for (final job in jobs) _TransferRow(queue: queue, job: job),
                ],
              ),
            ),
          ],
        ],
      ),
    );
  }
}

class _DeviceFileButtons extends StatelessWidget {
  const _DeviceFileButtons({required this.wall});

  final WallController wall;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: wall,
    builder: (context, _) {
      final sessions = wall.sessions.toList(growable: false);
      return ListenableBuilder(
        listenable: Listenable.merge(sessions),
        builder: (context, _) {
          final available = sessions.where((session) => session.canSendFiles);
          if (available.isEmpty) return const SizedBox.shrink();
          return Padding(
            padding: const EdgeInsets.only(top: 15),
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final session in available)
                  OutlinedButton.icon(
                    onPressed: () => showWallFiles(context, session),
                    icon: const Icon(Icons.folder_open_outlined, size: 17),
                    label: Text(
                      '浏览 ${session.label} 的文件',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
              ],
            ),
          );
        },
      );
    },
  );
}

class _TransferRow extends StatelessWidget {
  const _TransferRow({required this.queue, required this.job});

  final BulkTransferQueue queue;
  final BulkTransfer job;

  @override
  Widget build(BuildContext context) {
    final label = switch (job.phase) {
      'complete' => '已完成 · SHA-256 已校验',
      'failed' => CollaborationIssue(job.error ?? 'failed').message,
      'canceled' => '已取消',
      _ when job.canceling => '正在取消',
      'queued' => '等待发送',
      'transferring' => '${job.bytes ~/ 1024} / ${job.size ~/ 1024} KiB',
      'reconnecting' => '正在恢复传输',
      'paused' => '已暂停',
      _ => '正在准备',
    };
    return ListTile(
      contentPadding: EdgeInsets.zero,
      leading: const Icon(Icons.insert_drive_file_outlined),
      title: Text(job.name, overflow: TextOverflow.ellipsis),
      subtitle: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 5,
        children: [
          Text(
            label,
            style: job.phase == 'failed'
                ? TextStyle(color: Theme.of(context).colorScheme.error)
                : null,
          ),
          if (job.phase == 'transferring')
            LinearProgressIndicator(
              minHeight: 6,
              borderRadius: BorderRadius.circular(99),
              value: job.size > 0
                  ? (job.bytes / job.size).clamp(0, 1).toDouble()
                  : null,
            ),
        ],
      ),
      trailing: !job.terminal
          ? IconButton(
              onPressed: job.canceling ? null : () => queue.cancel(job),
              tooltip: '取消发送',
              icon: const Icon(Icons.close),
            )
          : job.phase == 'complete'
          ? Icon(
              Icons.check_circle_outline,
              color: NexDeskTokens.online(context),
            )
          : IconButton(
              onPressed: () => queue.retry(job),
              tooltip: '重试',
              icon: const Icon(Icons.refresh),
            ),
    );
  }
}

class _DropBorder extends CustomPainter {
  const _DropBorder(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final border = Path()
      ..addRRect(
        RRect.fromRectAndRadius(
          (Offset.zero & size).deflate(.6),
          const Radius.circular(_dropRadius),
        ),
      );
    final pen = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.2;
    for (final segment in border.computeMetrics()) {
      for (var start = 0.0; start < segment.length; start += 10) {
        canvas.drawPath(segment.extractPath(start, start + 6), pen);
      }
    }
  }

  @override
  bool shouldRepaint(_DropBorder oldDelegate) => color != oldDelegate.color;
}
