import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';
import 'nd_button.dart';

class NdModal extends StatelessWidget {
  const NdModal({
    super.key,
    required this.title,
    required this.child,
    this.badge,
    this.actions = const [],
    this.width = 440,
    this.closable = true,
    this.scrollable = true,
  });

  final String title;
  final Widget child;
  final Widget? badge;
  final List<Widget> actions;
  final double width;
  final bool closable, scrollable;

  static Future<T?> show<T>(
    BuildContext context, {
    required WidgetBuilder builder,
    bool barrierDismissible = true,
  }) {
    final captured = InheritedTheme.capture(
      from: context,
      to: Navigator.of(context, rootNavigator: true).context,
    );
    return showGeneralDialog<T>(
      context: context,
      barrierDismissible: barrierDismissible,
      barrierLabel: MaterialLocalizations.of(context).modalBarrierDismissLabel,
      barrierColor: NexDeskPalette.glassBase.withValues(alpha: .48),
      transitionDuration: NdMotion.feedback,
      pageBuilder: (context, _, _) => captured.wrap(builder(context)),
      transitionBuilder: (context, animation, _, child) => FadeTransition(
        opacity: animation,
        child: AnimatedBuilder(
          animation: animation,
          builder: (_, child) => Transform.translate(
            offset: Offset(0, (1 - animation.value) * NdSpace.xs),
            child: child,
          ),
          child: child,
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return SafeArea(
      child: Dialog(
        insetPadding: const EdgeInsets.all(NdSpace.xxl),
        backgroundColor: p.bgElevated,
        elevation: 0,
        surfaceTintColor: NexDeskPalette.clear,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(NdRadius.lg),
          side: BorderSide(color: p.borderStrong),
        ),
        clipBehavior: Clip.antiAlias,
        child: SizedBox(
          width: width,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  NdSpace.lg,
                  NdSpace.md,
                  NdSpace.sm,
                  NdSpace.md,
                ),
                child: Row(
                  spacing: NdSpace.sm,
                  children: [
                    Expanded(
                      child: Text(
                        title,
                        style: NdTextStyle.title.copyWith(color: p.text),
                      ),
                    ),
                    ?badge,
                    if (closable)
                      NdIconButton(
                        icon: Icons.close,
                        tooltip: '关闭',
                        size: NdButtonSize.sm,
                        onPressed: () => Navigator.of(context).pop(),
                      ),
                  ],
                ),
              ),
              Divider(height: 1, color: p.border),
              Flexible(
                child: scrollable
                    ? SingleChildScrollView(
                        padding: const EdgeInsets.all(NdSpace.lg),
                        child: child,
                      )
                    : child,
              ),
              if (actions.isNotEmpty)
                DecoratedBox(
                  decoration: BoxDecoration(
                    color: p.bgSubtle,
                    border: Border(top: BorderSide(color: p.border)),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(NdSpace.md),
                    child: Wrap(
                      spacing: NdSpace.sm,
                      runSpacing: NdSpace.sm,
                      alignment: WrapAlignment.end,
                      children: actions,
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}
