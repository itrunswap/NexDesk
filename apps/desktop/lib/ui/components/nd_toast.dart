import 'dart:async';

import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';
import 'nd_badge.dart';
import 'nd_button.dart';
import 'nd_card.dart';

class NdToastOverlay extends StatefulWidget {
  const NdToastOverlay({super.key, required this.child});

  final Widget child;

  static void show(
    BuildContext context,
    String message, {
    NdBadgeTone tone = NdBadgeTone.neutral,
  }) => notifier(context, tone: tone)(message);

  static ValueChanged<String> notifier(
    BuildContext context, {
    NdBadgeTone tone = NdBadgeTone.neutral,
  }) {
    final overlay = context.findAncestorStateOfType<_NdToastOverlayState>();
    if (overlay != null) return (message) => overlay._push(message, tone);
    final messenger = ScaffoldMessenger.maybeOf(context);
    return (message) {
      if (messenger != null && messenger.mounted) {
        messenger.showSnackBar(SnackBar(content: Text(message)));
      }
    };
  }

  @override
  State<NdToastOverlay> createState() => _NdToastOverlayState();
}

class _NdToastOverlayState extends State<NdToastOverlay> {
  final _messages = <({String text, NdBadgeTone tone, Timer timer})>[];

  void _push(String text, NdBadgeTone tone) {
    if (!mounted) return;
    late final Timer timer;
    timer = Timer(NdMotion.toast, () => _dismiss(timer));
    setState(() {
      if (_messages.length == 3) _messages.removeAt(0).timer.cancel();
      _messages.add((text: text, tone: tone, timer: timer));
    });
  }

  void _dismiss(Timer timer) {
    timer.cancel();
    if (mounted) {
      setState(() => _messages.removeWhere((entry) => entry.timer == timer));
    }
  }

  @override
  void dispose() {
    for (final message in _messages) {
      message.timer.cancel();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return Stack(
      fit: StackFit.expand,
      children: [
        widget.child,
        if (_messages.isNotEmpty)
          PositionedDirectional(
            end: NdSpace.lg,
            bottom: NdSpace.xxl,
            child: SafeArea(
              minimum: EdgeInsets.zero,
              child: ConstrainedBox(
                constraints: BoxConstraints(
                  maxWidth: (MediaQuery.sizeOf(context).width - 2 * NdSpace.lg)
                      .clamp(0, 340),
                ),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.end,
                  spacing: NdSpace.sm,
                  children: [
                    for (final message in _messages)
                      Semantics(
                        key: ObjectKey(message.timer),
                        liveRegion: true,
                        child: Material(
                          type: MaterialType.transparency,
                          child: DecoratedBox(
                            decoration: BoxDecoration(
                              borderRadius: BorderRadius.circular(NdRadius.lg),
                              boxShadow: p.elevation,
                            ),
                            child: NdCard(
                              padding: const EdgeInsets.fromLTRB(
                                NdSpace.md,
                                NdSpace.xs,
                                NdSpace.xs,
                                NdSpace.xs,
                              ),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                spacing: NdSpace.sm,
                                children: [
                                  Icon(
                                    switch (message.tone) {
                                      NdBadgeTone.green =>
                                        Icons.check_circle_outline,
                                      NdBadgeTone.danger => Icons.error_outline,
                                      _ => Icons.info_outline,
                                    },
                                    color: switch (message.tone) {
                                      NdBadgeTone.green => p.greenText,
                                      NdBadgeTone.danger => p.dangerText,
                                      _ => p.accentText,
                                    },
                                    size: 16,
                                  ),
                                  Flexible(
                                    child: Text(
                                      message.text,
                                      style: NdTextStyle.body.copyWith(
                                        color: p.text,
                                      ),
                                    ),
                                  ),
                                  NdIconButton(
                                    icon: Icons.close,
                                    tooltip: '关闭提示',
                                    size: NdButtonSize.sm,
                                    onPressed: () => _dismiss(message.timer),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),
      ],
    );
  }
}
