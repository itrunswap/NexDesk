import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show ScrollCacheExtent;

import '../ui/workspace_widgets.dart';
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
  Widget build(BuildContext context) {
    if (wall.focused case final session?) {
      return FocusSessionView(
        key: ValueKey(session.viewer),
        wall: wall,
        session: session,
        onTransfer: onTransfer == null ? null : () => onTransfer!(session),
      );
    }
    final tiles = wall.tiles;
    final selected = wall.selected;
    return FocusTraversalGroup(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(26, 20, 26, 14),
            child: Wrap(
              spacing: 12,
              runSpacing: 12,
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Wrap(
                  spacing: 9,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Text('屏幕墙', style: Theme.of(context).textTheme.titleLarge),
                    PillBadge('已开 ${wall.count}'),
                  ],
                ),
                _WallActions(
                  wall: wall,
                  selected: selected,
                  onConnect: onConnect,
                  onTransfer: onTransfer,
                ),
              ],
            ),
          ),
          if (wall.count > 0)
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.fromLTRB(26, 0, 26, 14),
              child: Row(
                spacing: 8,
                children: [
                  for (final session in wall.sessions)
                    _SessionTab(wall: wall, session: session),
                ],
              ),
            ),
          Expanded(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(26, 0, 26, 26),
              child: tiles.isEmpty
                  ? Align(
                      alignment: Alignment.topCenter,
                      child: SizedBox(
                        width: double.infinity,
                        child: WorkspaceCard(
                          padding: const EdgeInsets.all(28),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            spacing: 12,
                            children: [
                              Icon(
                                Icons.grid_view_outlined,
                                color: Theme.of(context).colorScheme.primary,
                                size: 26,
                              ),
                              Text(
                                wall.count == 0 ? '尚未打开远程桌面。' : '会话已在独立窗口中打开。',
                              ),
                              if (wall.count == 0)
                                FilledButton(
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
        columns * 144.0 + (columns - 1) * 16,
      );
      final grid = SizedBox(
        width: width,
        child: GridView.builder(
          key: const PageStorageKey('session-grid'),
          scrollCacheExtent: const ScrollCacheExtent.pixels(0),
          gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
            crossAxisCount: columns,
            crossAxisSpacing: 16,
            mainAxisSpacing: 16,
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

class _SessionTab extends StatelessWidget {
  const _SessionTab({required this.wall, required this.session});
  final WallController wall;
  final WallSession session;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final selected = wall.selected == session;
    return DecoratedBox(
      decoration: BoxDecoration(
        border: Border.all(color: colors.outlineVariant),
        color: selected ? colors.primaryContainer : colors.surface,
        borderRadius: BorderRadius.circular(9),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          TextButton(
            onPressed: () => session.inWindow
                ? wall.openTarget(session.target)
                : wall.select(session),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 158),
              child: Text(
                session.label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ),
          wallIconButton(
            icon: session.inWindow ? Icons.open_in_new : Icons.open_in_full,
            label: session.inWindow ? '打开独立窗口' : '专注 ${session.label}',
            onPressed: () => wall.openTarget(session.target),
          ),
          wallIconButton(
            icon: Icons.close,
            label: '断开 ${session.label}',
            onPressed: session.handoff ? null : () => wall.disconnect(session),
          ),
        ],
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
  });
  final WallController wall;
  final WallSession? selected;
  final VoidCallback onConnect;
  final void Function(WallSession?)? onTransfer;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: selected ?? wall,
    builder: (context, _) {
      final session = selected;
      final current = session != null && !session.inWindow && !session.handoff;
      return Wrap(
        spacing: 8,
        runSpacing: 7,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          OutlinedButton.icon(
            onPressed: wall.isFull ? null : onConnect,
            icon: const Icon(Icons.link, size: 17),
            label: const Text('连接'),
          ),
          ColumnPickerPopover(wall: wall),
          SyncPopover(wall: wall),
          OutlinedButton.icon(
            onPressed: onTransfer != null
                ? () => onTransfer!(
                    current && session.canSendFiles ? session : null,
                  )
                : current && session.canSendFiles
                ? () => showWallFiles(context, session)
                : null,
            icon: const Icon(Icons.upload_outlined, size: 17),
            label: const Text('传文件'),
          ),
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
        ],
      );
    },
  );

  Future<void> _disconnectAll(BuildContext context) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('断开屏幕墙内所有会话？'),
        content: const Text('当前嵌入的远程桌面会话将结束。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('全部断开'),
          ),
        ],
      ),
    );
    if (context.mounted && confirmed == true) wall.disconnectAll();
  }
}
