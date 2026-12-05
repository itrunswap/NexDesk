import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/file_panel.dart';
import '../lan/native_collaboration.dart';
import '../preview/native_preview.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import '../ui/workspace_widgets.dart';
import '../wall/wall_controller.dart';
import '../wall/wall_session.dart';
import 'bulk_transfer_queue.dart';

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

  void _notice(String message) => NdToastOverlay.show(context, message);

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
      final confirmed = await NdModal.show<bool>(
        context,
        builder: (_) => StatefulBuilder(
          builder: (context, update) => NdModal(
            title: '发送 ${files.length} 个项目',
            actions: [
              NdButton(
                variant: NdButtonVariant.ghost,
                onPressed: () => Navigator.pop(context),
                child: const Text('取消'),
              ),
              NdButton(
                variant: NdButtonVariant.accent,
                onPressed: selection.isEmpty
                    ? null
                    : () => Navigator.pop(context, true),
                child: Text('发送至 ${selection.length} 台设备'),
              ),
            ],
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: NdSpace.xs,
              children: [
                const Text('选择接收设备。文件将保存到对方的共享目录，同名文件保留两份。'),
                for (final session in sessions)
                  NdCheckbox(
                    label: session.label,
                    value: selection.contains(session.viewer),
                    onChanged: (value) => update(() {
                      if (value) {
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
    child: _DeviceFiles(
      wall: widget.wall,
      preferredViewer: widget.preferredViewer,
    ),
  );

  Widget _buildPage(BuildContext context, Widget? fileButtons) {
    final queue = widget.queue;
    final p = context.nd;
    final groups = <TransferTarget, List<BulkTransfer>>{};
    for (final job in queue.jobs) {
      (groups[job.target] ??= []).add(job);
    }
    return WorkspacePage(
      title: '传输',
      subtitle: '把文件拖进来，发送到已授权的设备',
      actions: Wrap(
        spacing: NdSpace.sm,
        runSpacing: NdSpace.sm,
        children: [
          NdButton(
            onPressed: _openFolder,
            icon: Icons.folder_outlined,
            child: const Text('打开接收文件夹'),
          ),
          NdButton(
            onPressed: queue.jobs.any((job) => job.terminal)
                ? queue.clearFinished
                : null,
            icon: Icons.delete_outline,
            child: const Text('清空已完成'),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.lg,
        children: [
          NdCard(
            padding: EdgeInsets.zero,
            clipBehavior: Clip.antiAlias,
            child: NdTappable(
              onPressed: queue.available ? _choose : null,
              builder: (context, states) => AnimatedContainer(
                duration: NdMotion.feedback,
                curve: NdMotion.ease,
                decoration: BoxDecoration(
                  borderRadius: BorderRadius.circular(NdRadius.lg),
                  color: states.contains(WidgetState.hovered)
                      ? p.bgHover
                      : NexDeskPalette.clear,
                  border: Border.all(
                    color: states.contains(WidgetState.focused)
                        ? p.borderFocus
                        : NexDeskPalette.clear,
                  ),
                ),
                padding: const EdgeInsets.symmetric(
                  vertical: 44,
                  horizontal: NdSpace.lg,
                ),
                child: Column(
                  spacing: NdSpace.sm,
                  children: [
                    Icon(
                      Icons.cloud_upload_outlined,
                      size: 32,
                      color: p.accentText,
                    ),
                    Text(
                      '拖文件到这里',
                      style: NdTextStyle.heading.copyWith(color: p.text),
                    ),
                    Text(
                      '或点击选择文件',
                      style: NdTextStyle.caption.copyWith(
                        color: p.textSecondary,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
          ?fileButtons,
          for (final MapEntry(key: target, value: jobs) in groups.entries)
            NdSectionCard(
              title: target.label,
              child: NdDataTable(
                headings: const ['文件', '传输进度', '操作'],
                numericColumns: const {1},
                rows: jobs
                    .map((job) => _transferRow(context, queue, job))
                    .toList(),
              ),
            ),
        ],
      ),
    );
  }
}

class _DeviceFiles extends StatefulWidget {
  const _DeviceFiles({required this.wall, this.preferredViewer});
  final WallController wall;
  final int? preferredViewer;

  @override
  State<_DeviceFiles> createState() => _DeviceFilesState();
}

class _DeviceFilesState extends State<_DeviceFiles> {
  late int? _viewer = widget.preferredViewer;

  @override
  void didUpdateWidget(covariant _DeviceFiles oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.preferredViewer != widget.preferredViewer) {
      _viewer = widget.preferredViewer;
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.wall,
    builder: (context, _) {
      final sessions = widget.wall.sessions.toList(growable: false);
      return ListenableBuilder(
        listenable: Listenable.merge(sessions),
        builder: (context, _) {
          final available = sessions.where((session) => session.canSendFiles);
          if (available.isEmpty) return const SizedBox.shrink();
          final selected = available
              .where((session) => session.viewer == _viewer)
              .firstOrNull;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.sm,
            children: [
              Wrap(
                spacing: NdSpace.sm,
                runSpacing: NdSpace.sm,
                children: [
                  for (final session in available)
                    NdButton(
                      active: selected == session,
                      onPressed: () {
                        session.release();
                        setState(
                          () => _viewer = selected == session
                              ? null
                              : session.viewer,
                        );
                      },
                      icon: Icons.folder_open_outlined,
                      child: Text(
                        '浏览 ${session.label} 的文件',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                ],
              ),
              if (selected?.collaboration case final backend?)
                FilePanel(
                  key: ValueKey(selected!.viewer),
                  embedded: true,
                  initialDirectory: selected.launch.settings.downloadRoot,
                  native: backend,
                  viewer: selected.viewer,
                  capabilities: selected.grant ?? 0,
                ),
            ],
          );
        },
      );
    },
  );
}

NdTableRow _transferRow(
  BuildContext context,
  BulkTransferQueue queue,
  BulkTransfer job,
) {
  final label = switch (job.phase) {
    'failed' => CollaborationIssue(job.error ?? 'failed').message,
    'canceled' => '已取消',
    _ when job.canceling => '正在取消',
    'queued' => '等待发送',
    'transferring' => '${job.bytes ~/ 1024} / ${job.size ~/ 1024} KiB',
    'reconnecting' => '正在恢复传输',
    'paused' => '已暂停',
    _ => '正在准备',
  };
  final p = context.nd;
  return NdTableRow(
    cells: [
      ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 216),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: NdSpace.sm,
          children: [
            Icon(
              Icons.insert_drive_file_outlined,
              size: 16,
              color: p.textSecondary,
            ),
            Flexible(
              child: Text(
                job.name,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ],
        ),
      ),
      if (job.phase == 'complete')
        const NdBadge('已完成 · SHA-256 已校验', tone: NdBadgeTone.green)
      else
        SizedBox(
          width: 160,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.xs,
            children: [
              Text(
                label,
                overflow: TextOverflow.ellipsis,
                style: job.phase == 'failed'
                    ? TextStyle(color: p.dangerText)
                    : null,
              ),
              if (job.phase == 'transferring')
                NdProgress(
                  value: job.size > 0
                      ? (job.bytes / job.size).clamp(0.0, 1.0)
                      : null,
                ),
            ],
          ),
        ),
      if (!job.terminal)
        NdIconButton(
          onPressed: job.canceling ? null : () => queue.cancel(job),
          size: NdButtonSize.sm,
          tooltip: '取消发送',
          icon: Icons.close,
        )
      else if (job.phase != 'complete')
        NdIconButton(
          onPressed: () => queue.retry(job),
          size: NdButtonSize.sm,
          tooltip: '重试',
          icon: Icons.refresh,
        )
      else
        const SizedBox.shrink(),
    ],
  );
}
