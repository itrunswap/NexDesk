import 'dart:async';

import 'package:flutter/material.dart';

import '../lan/native_collaboration.dart';
import '../lan/remote_surface.dart';
import '../lan/session_status.dart';
import '../session/session_display_controller.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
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
        NdToastOverlay.show(context, error.message, tone: NdBadgeTone.danger);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final session = widget.session;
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
            child: NdCard(
              padding: EdgeInsets.zero,
              active: widget.selected,
              clipBehavior: Clip.antiAlias,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  ColoredBox(
                    color: NexDeskPalette.videoBackdrop,
                    child: _video(session),
                  ),
                  PositionedDirectional(
                    top: NdSpace.sm,
                    start: NdSpace.sm,
                    end: 44,
                    child: Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: NdGlassChip(
                        label: session.label,
                        icon: Icons.desktop_windows_outlined,
                        frosted: false,
                      ),
                    ),
                  ),
                  PositionedDirectional(
                    top: NdSpace.sm,
                    end: NdSpace.sm,
                    child: NdGlassChip(
                      iconOnly: true,
                      frosted: false,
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
                  PositionedDirectional(
                    bottom: NdSpace.sm,
                    start: NdSpace.sm,
                    end: NdSpace.sm,
                    child: LayoutBuilder(
                      builder: (context, size) => Row(
                        spacing: NdSpace.xs,
                        children: [
                          Expanded(
                            child: Align(
                              alignment: AlignmentDirectional.centerStart,
                              child: Tooltip(
                                message: _engine(session),
                                child: NdGlassChip(
                                  label: _engine(session),
                                  mono: true,
                                  frosted: false,
                                ),
                              ),
                            ),
                          ),
                          ConstrainedBox(
                            constraints: BoxConstraints(
                              maxWidth:
                                  (size.maxWidth -
                                          NdButtonSize.sm.height -
                                          2 * NdSpace.xs)
                                      .clamp(0.0, double.infinity),
                            ),
                            child: Tooltip(
                              message: session.timing,
                              child: NdGlassChip(
                                label: session.timing,
                                mono: true,
                                frosted: false,
                              ),
                            ),
                          ),
                          NdGlassChip(
                            iconOnly: true,
                            frosted: false,
                            icon: Icons.open_in_full,
                            label: '打开专注视图',
                            onPressed: session.handoff
                                ? null
                                : () => widget.wall.focus(session),
                          ),
                        ],
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  static String _engine(WallSession session) =>
      [session.engineLabel, ?session.codecLabel].join(' · ');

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
        padding: const EdgeInsets.all(NdSpace.sm),
        child: Text(
          session.textureIssue ??
              (session.ready ? '正在加载画面…' : sessionProgress(frames.status)),
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          textAlign: TextAlign.center,
          style: NdTextStyle.caption.copyWith(color: NexDeskPalette.glassText),
        ),
      ),
    );
  }
}
