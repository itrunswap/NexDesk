import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../preview/native_preview.dart';
import '../session/cascading_menu.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'native_collaboration.dart';

class FilePanel extends StatefulWidget {
  const FilePanel({
    super.key,
    required this.native,
    required this.viewer,
    required this.capabilities,
    this.initialDirectory = '',
    this.embedded = false,
  });

  final NativeCollaboration native;
  final int viewer;
  final int capabilities;
  final String initialDirectory;
  final bool embedded;

  @override
  State<FilePanel> createState() => _FilePanelState();
}

class _FilePanelState extends State<FilePanel> {
  final _local = _Browser(false);
  final _remote = _Browser(true);
  final _root = TextEditingController();
  Timer? _timer;
  List<Map<String, Object?>> _tasks = const [];
  String? _issue;
  bool _rootOpen = false;

  bool get _upload =>
      widget.capabilities & CollaborationCapability.fileWrite.bit != 0;
  bool get _download =>
      widget.capabilities & CollaborationCapability.fileRead.bit != 0;

  @override
  void initState() {
    super.initState();
    final info = widget.native.inspect(widget.viewer);
    if (info['local_root'] case final String path) {
      _rootOpen = true;
      _root.text = path;
      unawaited(_open(_local, const []));
    } else if (widget.initialDirectory.isNotEmpty) {
      _root.text = widget.initialDirectory;
      unawaited(_chooseRoot());
    }
    unawaited(_open(_remote, const []));
    _timer = Timer.periodic(const Duration(milliseconds: 400), (_) {
      final tasks = _maps(widget.native.inspect(widget.viewer)['tasks']);
      final wasBusy = _tasks.any(_busy);
      setState(() => _tasks = tasks);
      if (wasBusy && !tasks.any(_busy)) {
        if (_rootOpen && !_local.loading) unawaited(_open(_local, _local.path));
        if (!_remote.loading) unawaited(_open(_remote, _remote.path));
      }
    });
  }

  @override
  void dispose() {
    _timer?.cancel();
    _root.dispose();
    super.dispose();
  }

  static bool _busy(Map<String, Object?> task) =>
      !const {'complete', 'failed', 'canceled'}.contains(task['phase']);

  Future<void> _chooseRoot() async {
    if (_root.text.trim().isEmpty) return;
    try {
      await widget.native.request(widget.viewer, {
        'operation': 'local_root',
        'path': _root.text.trim(),
      });
      if (!mounted) return;
      setState(() {
        _rootOpen = true;
        _issue = null;
      });
      await _open(_local, const []);
    } on CollaborationIssue catch (error) {
      if (mounted) setState(() => _issue = error.message);
    }
  }

  Future<void> _pickRoot() async {
    try {
      final path = await NativePreview.selectDirectory();
      if (!mounted || path == null) return;
      _root.text = path;
      await _chooseRoot();
    } on PlatformException {
      if (mounted) setState(() => _issue = '目录选择器不可用，请填写完整路径。');
    } on MissingPluginException {
      if (mounted) setState(() => _issue = '目录选择器不可用，请填写完整路径。');
    }
  }

  Future<void> _open(
    _Browser side,
    List<String> path, {
    bool more = false,
  }) async {
    if (side.loading || !mounted) return;
    setState(() {
      side.loading = true;
      side.issue = null;
    });
    try {
      final reply = await widget.native.request(widget.viewer, {
        'operation': 'list',
        'remote': side.remote,
        'path': path,
        'after': more ? side.cursor : null,
      });
      if (!mounted) return;
      final page = _map(reply['ok']);
      setState(() {
        if (!more) {
          side.entries.clear();
          side.selected.clear();
        }
        side.path = List.of(path);
        side.entries.addAll(_maps(page['entries']).map(_FileEntry.fromJson));
        side.sortEntries();
        side.cursor = page['next'] as String?;
      });
    } on CollaborationIssue catch (error) {
      if (mounted) setState(() => side.issue = error.message);
    } finally {
      if (mounted) setState(() => side.loading = false);
    }
  }

  Future<void> _send(_Dragged chosen, _Browser target) async {
    if (!_rootOpen || chosen.items.isEmpty || chosen.remote == target.remote) {
      return;
    }
    if (chosen.remote ? !_download : !_upload) return;
    final destination = List<String>.of(target.path);
    var policy = 'keep_both';
    final accepted = await NdModal.show<bool>(
      context,
      builder: (context) => StatefulBuilder(
        builder: (context, select) => NdModal(
          title: chosen.remote ? '下载到主控端' : '上传到被控端',
          actions: [
            NdButton(
              variant: NdButtonVariant.ghost,
              onPressed: () => Navigator.pop(context, false),
              child: const Text('取消'),
            ),
            NdButton(
              variant: NdButtonVariant.accent,
              onPressed: () => Navigator.pop(context, true),
              child: const Text('开始传输'),
            ),
          ],
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text('${chosen.items.length} 项'),
              Text(
                '目标目录  ${_relative(destination)}',
                overflow: TextOverflow.ellipsis,
              ),
              const SizedBox(height: NdSpace.md),
              NdSelect<String>(
                value: policy,
                label: '遇到同名项目',
                options: const {
                  'keep_both': '保留两份',
                  'skip': '跳过',
                  'replace': '替换同名文件，合并同名目录',
                },
                onChanged: (value) =>
                    select(() => policy = value ?? 'keep_both'),
              ),
            ],
          ),
        ),
      ),
    );
    if (!mounted || accepted != true) return;
    await _command({
      'operation': 'transfer',
      'transfer': {
        'direction': chosen.remote ? 'download' : 'upload',
        'source': chosen.path,
        'destination': destination,
        'items': chosen.items,
        'conflict': policy,
      },
    });
  }

  Future<void> _command(Map<String, Object?> fields) async {
    try {
      await widget.native.request(widget.viewer, fields);
      if (mounted) setState(() => _issue = null);
    } on CollaborationIssue catch (error) {
      if (mounted) setState(() => _issue = error.message);
    }
  }

  _Dragged _selection(_Browser side) =>
      _Dragged(side.remote, List.of(side.path), side.selected.toList());

  @override
  Widget build(BuildContext context) {
    final panel = SizedBox(
      height: 592,
      child: LayoutBuilder(
        builder: (context, viewport) {
          final compact = viewport.maxWidth < 588;
          final height = compact && _tasks.isNotEmpty ? 524.0 : 404.0;
          final content = _content(compact: compact);
          return viewport.maxHeight < height
              ? SingleChildScrollView(
                  child: SizedBox(height: height, child: content),
                )
              : content;
        },
      ),
    );
    if (widget.embedded) {
      return NdSectionCard(
        title: '文件传输',
        description: '选择项目后发送，或拖入另一侧当前目录。',
        child: panel,
      );
    }
    return NdModal(
      title: '文件传输',
      width: 1040,
      scrollable: false,
      closable: false,
      actions: [
        NdButton(
          variant: NdButtonVariant.ghost,
          onPressed: () => Navigator.pop(context),
          child: const Text('关闭文件面板'),
        ),
      ],
      child: Padding(padding: const EdgeInsets.all(NdSpace.lg), child: panel),
    );
  }

  Widget _content({required bool compact}) {
    final busy = _tasks.any(_busy);
    final browsers = [
      Expanded(child: _pane(_local)),
      Expanded(child: _pane(_remote)),
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: NdSpace.sm,
      children: [
        Text('主控端目录完整路径', style: NdTextStyle.caption),
        Row(
          spacing: NdSpace.sm,
          children: [
            Expanded(
              child: NdInput(
                controller: _root,
                hint: '主控端目录完整路径',
                mono: true,
                suffix: NdIconButton(
                  tooltip: '选择主控端目录',
                  size: NdButtonSize.sm,
                  icon: Icons.folder_open_outlined,
                  onPressed: busy ? null : _pickRoot,
                ),
                onSubmitted: (_) => _chooseRoot(),
                enabled: !busy,
              ),
            ),
            NdButton(
              onPressed: busy ? null : _chooseRoot,
              child: const Text('打开目录'),
            ),
          ],
        ),
        if (_issue case final issue?)
          Text(issue, style: TextStyle(color: context.nd.dangerText)),
        Expanded(
          child: Flex(
            direction: compact ? Axis.vertical : Axis.horizontal,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.sm,
            children: browsers,
          ),
        ),
        if (_tasks.isNotEmpty)
          SizedBox(
            height: 112,
            child: ListView(
              children: [
                NdDataTable(
                  headings: const ['项目', '进度', '操作'],
                  numericColumns: const {1},
                  rows: _tasks.reversed.map(_taskRow).toList(),
                ),
              ],
            ),
          ),
      ],
    );
  }

  Widget _pane(_Browser side) => DragTarget<_Dragged>(
    onWillAcceptWithDetails: (details) =>
        _rootOpen &&
        details.data.remote != side.remote &&
        (side.remote ? _upload : _download),
    onAcceptWithDetails: (details) => _send(details.data, side),
    builder: (context, candidates, _) {
      final canSend = side.remote ? _download : _upload;
      return NdCard(
        active: candidates.isNotEmpty,
        padding: EdgeInsets.zero,
        clipBehavior: Clip.antiAlias,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ListTile(
              dense: true,
              title: Text(side.remote ? '被控端' : '主控端'),
              subtitle: Text(
                _relative(side.path),
                style: NdTextStyle.mono,
                overflow: TextOverflow.ellipsis,
              ),
              trailing: Wrap(
                spacing: NdSpace.xs,
                children: [
                  NdIconButton(
                    tooltip: '上一级',
                    size: NdButtonSize.sm,
                    onPressed: side.path.isEmpty || side.loading
                        ? null
                        : () => _open(
                            side,
                            side.path.sublist(0, side.path.length - 1),
                          ),
                    icon: Icons.arrow_upward,
                  ),
                  NdIconButton(
                    tooltip: '刷新',
                    size: NdButtonSize.sm,
                    onPressed: side.loading || !side.remote && !_rootOpen
                        ? null
                        : () => _open(side, side.path),
                    icon: Icons.refresh,
                  ),
                  NdMenu(
                    width: 124,
                    onOpenChanged: (_) {},
                    anchor: (menu) => NdIconButton(
                      tooltip: '排列项目',
                      size: NdButtonSize.sm,
                      icon: Icons.sort,
                      onPressed: () => menu.toggle(),
                    ),
                    items: [
                      for (final bySize in [false, true])
                        NdMenuItem(
                          bySize ? '按大小' : '按名称',
                          selected: bySize == side.bySize,
                          onPressed: () => setState(() {
                            side.bySize = bySize;
                            side.sortEntries();
                          }),
                        ),
                    ],
                  ),
                ],
              ),
            ),
            if (side.loading) const NdProgress(),
            if (side.issue case final issue?)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: NdSpace.md),
                child: Text(issue),
              ),
            Expanded(
              child: ListView.builder(
                itemCount: side.entries.length + (side.cursor == null ? 0 : 1),
                itemBuilder: (context, index) {
                  if (index == side.entries.length) {
                    return NdButton(
                      variant: NdButtonVariant.ghost,
                      onPressed: side.loading
                          ? null
                          : () => _open(side, side.path, more: true),
                      child: const Text('加载更多'),
                    );
                  }
                  return _entry(side, side.entries[index], canSend);
                },
              ),
            ),
            Padding(
              padding: const EdgeInsets.all(NdSpace.sm),
              child: Align(
                alignment: Alignment.centerRight,
                child: NdButton(
                  onPressed: canSend && _rootOpen && side.selected.isNotEmpty
                      ? () => _send(
                          _selection(side),
                          side.remote ? _local : _remote,
                        )
                      : null,
                  child: Text(side.remote ? '下载所选项目' : '上传所选项目'),
                ),
              ),
            ),
          ],
        ),
      );
    },
  );

  Widget _entry(_Browser side, _FileEntry entry, bool canSend) {
    final selected = side.selected.contains(entry.name);
    final row = ListTile(
      dense: true,
      leading: Icon(
        entry.folder ? Icons.folder_outlined : Icons.insert_drive_file_outlined,
      ),
      title: Text(entry.name, overflow: TextOverflow.ellipsis),
      subtitle: entry.folder
          ? null
          : Text(_size(entry.size), style: NdTextStyle.tnum),
      onTap: entry.folder
          ? () => _open(side, [...side.path, entry.name])
          : canSend
          ? () => setState(
              () => selected
                  ? side.selected.remove(entry.name)
                  : side.selected.add(entry.name),
            )
          : null,
      trailing: canSend
          ? NdCheckbox(
              iconOnly: true,
              label: '选择 ${entry.name}',
              value: selected,
              onChanged: (value) => setState(() {
                if (value) {
                  side.selected.add(entry.name);
                } else {
                  side.selected.remove(entry.name);
                }
              }),
            )
          : null,
    );
    return canSend
        ? Draggable<_Dragged>(
            data: selected
                ? _selection(side)
                : _Dragged(side.remote, List.of(side.path), [entry.name]),
            feedback: Material(
              type: MaterialType.transparency,
              child: NdGlassChip(
                label: selected ? '${side.selected.length} 项' : entry.name,
              ),
            ),
            child: row,
          )
        : row;
  }

  NdTableRow _taskRow(Map<String, Object?> task) {
    final phase = task['phase'] as String? ?? '';
    final id = task['id'] as int;
    final sent = task['bytes'] as int? ?? 0;
    final total = task['size'] as int? ?? 0;
    final title = switch (phase) {
      'queued' => '排队中',
      'scanning' => '扫描中',
      'transferring' => '${_size(sent)} / ${_size(total)}',
      'paused' => '已暂停',
      'reconnecting' => '等待重连',
      'complete' => '已完成',
      'canceled' => '已取消',
      _ => CollaborationIssue(task['error'] as String? ?? 'io').message,
    };
    return NdTableRow(
      key: ValueKey(id),
      cells: [
        SizedBox(
          width: 144,
          child: Row(
            spacing: NdSpace.xs,
            children: [
              Icon(
                task['direction'] == 'download' ? Icons.download : Icons.upload,
                size: 16,
              ),
              Expanded(
                child: Text(
                  task['label']?.toString() ?? '',
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ],
          ),
        ),
        if (phase == 'complete')
          const NdBadge('已完成 · SHA-256 已校验', tone: NdBadgeTone.green)
        else
          SizedBox(
            width: 156,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: NdSpace.xs,
              children: [
                Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: phase == 'failed'
                      ? TextStyle(color: context.nd.dangerText)
                      : null,
                ),
                if (phase == 'transferring')
                  NdProgress(
                    value: total > 0 ? (sent / total).clamp(0.0, 1.0) : null,
                  ),
              ],
            ),
          ),
        if (_busy(task))
          Wrap(
            children: [
              NdIconButton(
                tooltip: phase == 'paused' ? '继续' : '暂停',
                icon: phase == 'paused' ? Icons.play_arrow : Icons.pause,
                onPressed: () => _command({
                  'operation': 'task',
                  'task': id,
                  'control': phase == 'paused' ? 'resume' : 'pause',
                }),
              ),
              NdIconButton(
                tooltip: '取消任务',
                size: NdButtonSize.sm,
                icon: Icons.cancel_outlined,
                onPressed: () => _command({
                  'operation': 'task',
                  'task': id,
                  'control': 'cancel',
                }),
              ),
            ],
          )
        else if (phase == 'failed' || phase == 'canceled')
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => _command({'operation': 'retry', 'task': id}),
            child: const Text('从头重试'),
          )
        else
          const SizedBox.shrink(),
      ],
    );
  }
}

class _Browser {
  _Browser(this.remote);
  final bool remote;
  final entries = <_FileEntry>[];
  final selected = <String>{};
  List<String> path = const [];
  bool loading = false;
  bool bySize = false;
  String? cursor, issue;

  void sortEntries() {
    entries.sort((first, second) {
      if (first.folder != second.folder) return first.folder ? -1 : 1;
      final order = bySize && !first.folder
          ? second.size.compareTo(first.size)
          : 0;
      return order == 0 ? first.name.compareTo(second.name) : order;
    });
  }
}

class _FileEntry {
  const _FileEntry(this.name, this.folder, this.size);
  factory _FileEntry.fromJson(Map<String, Object?> json) => _FileEntry(
    json['name'] as String,
    json['kind'] == 'directory',
    json['size'] as int,
  );
  final String name;
  final bool folder;
  final int size;
}

class _Dragged {
  const _Dragged(this.remote, this.path, this.items);
  final bool remote;
  final List<String> path, items;
}

String _relative(List<String> value) =>
    value.isEmpty ? '/' : '/${value.join('/')}';
String _size(int value) => value < 1024
    ? '$value B'
    : (value < 1024 * 1024
          ? '${(value / 1024).toStringAsFixed(1)} KiB'
          : '${(value / (1024 * 1024)).toStringAsFixed(1)} MiB');

Map<String, Object?> _map(Object? value) =>
    value is Map ? value.cast<String, Object?>() : const {};
List<Map<String, Object?>> _maps(Object? value) => value is List
    ? value.whereType<Map>().map((v) => v.cast<String, Object?>()).toList()
    : const [];
