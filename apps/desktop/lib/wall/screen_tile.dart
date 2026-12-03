import 'dart:async';

import 'package:flutter/material.dart';

import '../lan/native_collaboration.dart';
import '../lan/remote_surface.dart';
import '../lan/session_status.dart';
import '../ui/nexdesk_theme.dart';
import 'wall_controller.dart';
import 'wall_session.dart';

class ScreenTile extends StatefulWidget {
  const ScreenTile({
    super.key,
    required this.wall,
    required this.session,
    required this.selected,
  });

  final WallController wall;
  final WallSession session;
  final bool selected;

  @override
  State<ScreenTile> createState() => _ScreenTileState();
}

class _ScreenTileState extends State<ScreenTile> {
  final _focus = FocusNode(debugLabel: 'screen wall tile');

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.wall.tileVisibility(widget.session, this, true);
    });
  }

  @override
  void dispose() {
    final session = widget.session;
    final wall = widget.wall;
    // The gallery can replace a tile during layout. Detach after that frame.
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => wall.tileVisibility(session, this, false),
    );
    _focus.dispose();
    super.dispose();
  }

  Future<void> _mute() async {
    try {
      await widget.session.toggleMute();
    } on CollaborationIssue catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.message)));
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final session = widget.session;
    final colors = Theme.of(context).colorScheme;
    return ListenableBuilder(
      listenable: session,
      builder: (context, _) => Semantics(
        label: session.label,
        selected: widget.selected,
        button: true,
        onTap: () => widget.wall.focus(session),
        child: MouseRegion(
          cursor: SystemMouseCursors.click,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () => widget.wall.select(session),
            onDoubleTap: () => widget.wall.focus(session),
            child: DecoratedBox(
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(14),
                boxShadow: [
                  BoxShadow(
                    color: widget.selected
                        ? colors.primary.withValues(alpha: .16)
                        : Colors.black.withValues(alpha: .08),
                    blurRadius: widget.selected ? 20 : 8,
                    offset: const Offset(0, 3),
                  ),
                ],
              ),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(14),
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    ColoredBox(
                      color: const Color(0xFF171610),
                      child: _video(session),
                    ),
                    Positioned(
                      top: 10,
                      right: 10,
                      child: _TileButton(
                        icon: session.volume == 0
                            ? Icons.volume_off_outlined
                            : Icons.volume_up_outlined,
                        label: session.volume == 0 ? '恢复声音' : '静音',
                        onPressed:
                            session.allows(CollaborationCapability.audio) &&
                                !session.handoff
                            ? () => unawaited(_mute())
                            : null,
                      ),
                    ),
                    Positioned(
                      bottom: 10,
                      left: 10,
                      right: 10,
                      child: LayoutBuilder(
                        builder: (context, size) => Row(
                          spacing: 6,
                          children: [
                            Expanded(
                              child: Align(
                                alignment: Alignment.centerLeft,
                                child: _TileBadge(session.label),
                              ),
                            ),
                            if (size.maxWidth >= 210)
                              _TileBadge(session.routeLabel),
                            if (size.maxWidth >= 145)
                              _TileBadge(session.fpsLabel),
                            _TileButton(
                              icon: Icons.settings_outlined,
                              label: '打开专注视图',
                              onPressed: () => widget.wall.focus(session),
                            ),
                          ],
                        ),
                      ),
                    ),
                    IgnorePointer(
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          border: Border.all(
                            color: widget.selected
                                ? NexDeskTokens.accentBorder
                                : colors.outline,
                            width: widget.selected ? 2.5 : 1,
                          ),
                          borderRadius: BorderRadius.circular(14),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _video(WallSession session) {
    final frames = session.frames;
    final texture = session.texture;
    if (session.ready &&
        texture != null &&
        frames.width > 0 &&
        frames.height > 0) {
      final preferences = session.preferences;
      return RemoteSurface(
        send: widget.wall.sendInput,
        cursorChanges: session.native.cursorChanges,
        viewer: session.viewer,
        measurements: session.measurements,
        texture: texture,
        focus: _focus,
        frameWidth: frames.width,
        frameHeight: frames.height,
        generation: session.info.generation,
        canInput: widget.selected && session.canControl,
        wheelSpeed: preferences.wheelSpeed,
        invertWheel: preferences.enabled('invert_wheel'),
        swapButtons: preferences.enabled('swap_buttons'),
        forwardShortcuts: preferences.enabled(
          'forward_shortcuts',
          defaultValue: true,
        ),
        onSelectPreview: () => widget.wall.select(session),
        onOpenPreview: () => widget.wall.focus(session),
      );
    }
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(8),
        child: Text(
          session.textureIssue ??
              (session.ready ? '正在加载画面…' : sessionProgress(frames.status)),
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          textAlign: TextAlign.center,
          style: const TextStyle(color: Colors.white70, fontSize: 12),
        ),
      ),
    );
  }
}

class _TileBadge extends StatelessWidget {
  const _TileBadge(this.label);
  final String label;

  @override
  Widget build(BuildContext context) => DecoratedBox(
    decoration: BoxDecoration(
      color: Theme.of(context).colorScheme.surface.withValues(alpha: .94),
      borderRadius: BorderRadius.circular(7),
    ),
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
      child: Text(
        label,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: Theme.of(context).textTheme.labelMedium
            ?.copyWith(fontSize: 11.5),
      ),
    ),
  );
}

class _TileButton extends StatelessWidget {
  const _TileButton({
    required this.icon,
    required this.label,
    required this.onPressed,
  });
  final IconData icon;
  final String label;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) => IconButton(
    onPressed: onPressed,
    icon: Icon(icon, size: 16),
    tooltip: label,
    style: IconButton.styleFrom(
      fixedSize: const Size.square(30),
      minimumSize: const Size.square(30),
      padding: EdgeInsets.zero,
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
      backgroundColor: Theme.of(context).colorScheme.surface
          .withValues(alpha: .92),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
    ),
  );
}
