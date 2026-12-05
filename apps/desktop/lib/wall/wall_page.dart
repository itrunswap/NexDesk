import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show ScrollCacheExtent;

import '../ui/anchored_popover.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'column_picker_popover.dart';
import 'focus_session_view.dart';
import 'screen_tile.dart';
import 'sync_popover.dart';
import 'wall_controller.dart';
import 'wall_session.dart';
import 'wall_session_actions.dart';

class WallPage extends StatelessWidget {
  const WallPage({
    super.key,
    required this.wall,
    required this.onConnect,
    this.onTransfer,
  });
  final WallController wall;
  final VoidCallback onConnect;
  final void Function(WallSession?)? onTransfer;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: wall,
    builder: (context, _) => _workspace(context),
  );

  Widget _workspace(BuildContext context) {
    if (wall.focused case final session?) {
      return FocusSessionView(
        key: ValueKey(session.viewer),
        wall: wall,
        session: session,
        onTransfer: onTransfer == null ? null : () => onTransfer!(session),
      );
    }
    final tiles = wall.tiles;
    return FocusTraversalGroup(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _WallHeader(wall: wall, onConnect: onConnect, onTransfer: onTransfer),
          Expanded(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(
                NdSpace.lg,
                0,
                NdSpace.lg,
                NdSpace.lg,
              ),
              child: tiles.isEmpty
                  ? Align(
                      alignment: Alignment.topCenter,
                      child: SizedBox(
                        width: double.infinity,
                        child: NdCard(
                          padding: const EdgeInsets.all(NdSpace.xxl),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            spacing: NdSpace.md,
                            children: [
                              Icon(
                                Icons.grid_view_outlined,
                                color: context.nd.accentText,
                                size: 26,
                              ),
                              Text(
                                wall.count == 0 ? '尚未打开远程桌面。' : '会话已在独立窗口中打开。',
                              ),
                              if (wall.count == 0)
                                NdButton(
                                  variant: NdButtonVariant.accent,
                                  onPressed: onConnect,
                                  child: const Text('连接设备'),
                                ),
                            ],
                          ),
                        ),
                      ),
                    )
                  : _WallGrid(wall: wall, tiles: tiles),
            ),
          ),
        ],
      ),
    );
  }
}

class _WallGrid extends StatelessWidget {
  const _WallGrid({required this.wall, required this.tiles});
  final WallController wall;
  final List<WallSession> tiles;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, space) {
      final columns = wall.columnsFor(space.maxWidth, tiles.length);
      ScreenTile item(WallSession session) => ScreenTile(
        key: ValueKey(session.viewer),
        wall: wall,
        session: session,
        selected: wall.selected == session,
      );
      if (wall.columns == 0 && tiles.length == 1) {
        return Padding(
          padding: const EdgeInsets.only(bottom: 1),
          child: item(tiles.single),
        );
      }
      final width = math.max(
        space.maxWidth,
        columns * 144.0 + (columns - 1) * NdSpace.lg,
      );
      final grid = SizedBox(
        width: width,
        child: GridView.builder(
          key: const PageStorageKey('session-grid'),
          scrollCacheExtent: const ScrollCacheExtent.pixels(0),
          gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
            crossAxisCount: columns,
            crossAxisSpacing: NdSpace.lg,
            mainAxisSpacing: NdSpace.lg,
            childAspectRatio: 16 / 10,
          ),
          findChildIndexCallback: (key) {
            final index = tiles.indexWhere(
              (session) => key == ValueKey(session.viewer),
            );
            return index == -1 ? null : index;
          },
          itemCount: tiles.length,
          itemBuilder: (_, index) => item(tiles[index]),
        ),
      );
      return width <= space.maxWidth
          ? grid
          : SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: grid,
            );
    },
  );
}

class _WallHeader extends StatelessWidget {
  const _WallHeader({
    required this.wall,
    required this.onConnect,
    required this.onTransfer,
  });

  final WallController wall;
  final VoidCallback onConnect;
  final void Function(WallSession?)? onTransfer;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(
      horizontal: NdSpace.lg,
      vertical: NdSpace.sm,
    ),
    child: LayoutBuilder(
      builder: (context, box) {
        final compact = box.maxWidth < 716;
        final foldActions = box.maxWidth < 368;
        final actions = _WallActions(
          wall: wall,
          selected: wall.selected,
          onConnect: onConnect,
          onTransfer: onTransfer,
          compact: compact,
          wrap: foldActions,
        );
        return Row(
          key: const ValueKey('wall-toolbar'),
          spacing: NdSpace.sm,
          children: [
            if (box.maxWidth >= 172)
              Text('屏幕墙', style: Theme.of(context).textTheme.titleLarge),
            NdBadge('已开 ${wall.count}', tone: NdBadgeTone.blue, mono: true),
            Expanded(child: _WallTabs(wall: wall)),
            if (foldActions)
              AnchoredPopover(
                width: 204,
                anchor: (_, menu) => NdIconButton(
                  icon: Icons.tune,
                  tooltip: '屏幕墙操作',
                  onPressed: () => menu.isOpen ? menu.close() : menu.open(),
                ),
                panel: (_, _) => actions,
              )
            else
              actions,
          ],
        );
      },
    ),
  );
}

class _WallTabs extends StatelessWidget {
  const _WallTabs({required this.wall});
  final WallController wall;
  static const _tabWidth = 156.0;
  static const _gap = NdSpace.xs;

  @override
  Widget build(BuildContext context) {
    final sessions = wall.sessions.toList(growable: false);
    if (sessions.isEmpty) return const SizedBox.shrink();
    return LayoutBuilder(
      builder: (context, box) {
        final totalWidth = sessions.length * (_tabWidth + _gap) - _gap;
        final capacity = totalWidth <= box.maxWidth
            ? sessions.length
            : ((box.maxWidth - NdButtonSize.sm.height) / (_tabWidth + _gap))
                  .floor()
                  .clamp(0, sessions.length);
        final hidden = sessions.skip(capacity).toList(growable: false);
        return Row(
          spacing: _gap,
          children: [
            for (final session in sessions.take(capacity))
              SizedBox(
                width: _tabWidth,
                child: _SessionTab(wall: wall, session: session),
              ),
            if (hidden.isNotEmpty)
              AnchoredPopover(
                width: 300,
                anchor: (_, menu) => NdIconButton(
                  key: const ValueKey('wall-tab-overflow'),
                  tooltip: '更多会话（${hidden.length}）',
                  icon: Icons.more_horiz,
                  size: NdButtonSize.sm,
                  active: hidden.contains(wall.selected),
                  onPressed: () => menu.isOpen ? menu.close() : menu.open(),
                ),
                panel: (_, menu) => Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  spacing: NdSpace.xs,
                  children: [
                    for (final session in hidden)
                      _SessionTab(
                        wall: wall,
                        session: session,
                        onChoose: menu.close,
                      ),
                  ],
                ),
              ),
          ],
        );
      },
    );
  }
}

class _SessionTab extends StatelessWidget {
  const _SessionTab({required this.wall, required this.session, this.onChoose});
  final WallController wall;
  final WallSession session;
  final VoidCallback? onChoose;

  void _open() {
    onChoose?.call();
    wall.openTarget(session.target);
  }

  @override
  Widget build(BuildContext context) {
    final selected = wall.selected == session;
    final p = context.nd;
    return ListenableBuilder(
      listenable: session,
      builder: (context, _) => Container(
        height: 30,
        padding: const EdgeInsetsDirectional.only(start: NdSpace.xs),
        decoration: BoxDecoration(
          color: selected ? Color.alphaBlend(p.accentSoft, p.bgCard) : p.bgCard,
          border: Border.all(color: selected ? p.borderFocus : p.border),
          borderRadius: BorderRadius.circular(NdRadius.sm),
        ),
        child: Row(
          spacing: NdSpace.xs,
          children: [
            NdStatusDot(color: session.ready ? p.green : p.textMuted),
            Expanded(
              child: GestureDetector(
                onDoubleTap: session.handoff ? null : _open,
                child: Tooltip(
                  message: session.label,
                  child: NdButton(
                    variant: NdButtonVariant.ghost,
                    size: NdButtonSize.sm,
                    alignment: AlignmentDirectional.centerStart,
                    padding: EdgeInsets.zero,
                    onPressed: session.handoff
                        ? null
                        : () {
                            onChoose?.call();
                            if (session.inWindow) {
                              wall.openTarget(session.target);
                            } else {
                              wall.select(session);
                            }
                          },
                    child: Text(
                      session.label,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
                ),
              ),
            ),
            NdIconButton(
              size: NdButtonSize.sm,
              icon: session.inWindow ? Icons.open_in_new : Icons.open_in_full,
              tooltip: session.inWindow ? '打开独立窗口' : '专注 ${session.label}',
              onPressed: session.handoff ? null : _open,
            ),
            NdIconButton(
              size: NdButtonSize.sm,
              icon: Icons.close,
              tooltip: '断开 ${session.label}',
              onPressed: session.handoff
                  ? null
                  : () {
                      onChoose?.call();
                      wall.disconnect(session);
                    },
            ),
          ],
        ),
      ),
    );
  }
}

class _WallActions extends StatelessWidget {
  const _WallActions({
    required this.wall,
    required this.selected,
    required this.onConnect,
    required this.onTransfer,
    required this.compact,
    required this.wrap,
  });
  final WallController wall;
  final WallSession? selected;
  final bool compact, wrap;
  final VoidCallback onConnect;
  final void Function(WallSession?)? onTransfer;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: selected ?? wall,
    builder: (context, _) {
      final session = selected;
      final current = session != null && !session.inWindow && !session.handoff;
      final transfer = onTransfer != null
          ? () => onTransfer!(current && session.canSendFiles ? session : null)
          : current && session.canSendFiles
          ? () => showWallFiles(context, session)
          : null;
      final actions = [
        _action(Icons.link, '连接', wall.isFull ? null : onConnect, accent: true),
        ColumnPickerPopover(wall: wall, compact: compact && !wrap),
        SyncPopover(wall: wall, compact: compact && !wrap),
        _action(Icons.upload_outlined, '传文件', transfer),
        wallIconButton(
          icon: Icons.open_in_new,
          label: '弹出独立窗口',
          onPressed: current && session.ready
              ? () => popOutWallSession(context, wall, session)
              : null,
        ),
        wallIconButton(
          icon: Icons.power_settings_new,
          label: '断开屏幕墙内所有会话',
          onPressed: wall.tiles.isNotEmpty
              ? () => _disconnectAll(context)
              : null,
        ),
      ];
      return wrap
          ? Wrap(spacing: NdSpace.xs, runSpacing: NdSpace.xs, children: actions)
          : Row(
              mainAxisSize: MainAxisSize.min,
              spacing: NdSpace.xs,
              children: actions,
            );
    },
  );

  Widget _action(
    IconData icon,
    String label,
    VoidCallback? onPressed, {
    bool accent = false,
  }) {
    final variant = accent ? NdButtonVariant.accent : NdButtonVariant.secondary;
    return compact && !wrap
        ? NdIconButton(
            icon: icon,
            tooltip: label,
            onPressed: onPressed,
            variant: variant,
          )
        : NdButton(
            icon: icon,
            onPressed: onPressed,
            variant: variant,
            child: Text(label),
          );
  }

  Future<void> _disconnectAll(BuildContext context) async {
    final confirmed = await NdModal.show<bool>(
      context,
      builder: (context) => NdModal(
        title: '断开屏幕墙内所有会话？',
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          NdButton(
            variant: NdButtonVariant.danger,
            onPressed: () => Navigator.pop(context, true),
            child: const Text('全部断开'),
          ),
        ],
        child: const Text('当前嵌入的远程桌面会话将结束。'),
      ),
    );
    if (context.mounted && confirmed == true) wall.disconnectAll();
  }
}
