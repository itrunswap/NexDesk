import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';

class NdMenuController {
  _MenuPopupState? _popup;

  bool get isOpen => _popup?._open ?? false;

  void open() => _popup?._show();
  void close() => _popup?._close();
  void toggle() => isOpen ? close() : open();
}

class NdMenu extends StatelessWidget {
  const NdMenu({
    super.key,
    required this.anchor,
    required this.items,
    this.onOpenChanged,
    this.controller,
    this.width = 272,
    this.maxHeight = double.infinity,
    this.alignmentOffset = const Offset(0, 6),
  });

  final Widget Function(NdMenuController) anchor;
  final List<Widget> items;
  final ValueChanged<bool>? onOpenChanged;
  final NdMenuController? controller;
  final double width, maxHeight;
  final Offset alignmentOffset;

  @override
  Widget build(BuildContext context) => _MenuPopup(
    anchor: anchor,
    items: items,
    width: width,
    maxHeight: maxHeight,
    offset: alignmentOffset,
    controller: controller,
    onOpenChanged: onOpenChanged,
  );
}

class NdSubmenu extends StatelessWidget {
  const NdSubmenu(
    this.label,
    this.items, {
    super.key,
    this.icon,
    this.value,
    this.width = 200,
    this.onOpen,
  });

  final String label;
  final List<Widget> items;
  final IconData? icon;
  final String? value;
  final double width;
  final VoidCallback? onOpen;

  @override
  Widget build(BuildContext context) {
    final parent = _MenuScope.of(context)!;
    return _MenuPopup(
      parent: parent,
      items: items,
      width: width,
      maxHeight: 440,
      offset: const Offset(0, 6),
      onOpenChanged: (open) {
        if (open) onOpen?.call();
      },
      anchor: (menu) => MouseRegion(
        onEnter: (_) => parent._hover(menu._popup),
        onExit: (_) => parent._cancelHover(),
        child: _MenuRow(
          label: label,
          icon: icon,
          value: value,
          expanded: menu.isOpen,
          onPressed: menu.toggle,
          onKeyEvent: (_, event) {
            if (event is KeyDownEvent) {
              if (event.logicalKey == LogicalKeyboardKey.arrowRight) {
                menu.open();
                return KeyEventResult.handled;
              }
              if (event.logicalKey == LogicalKeyboardKey.arrowLeft &&
                  parent.widget.parent != null) {
                parent._close();
                return KeyEventResult.handled;
              }
            }
            return KeyEventResult.ignored;
          },
        ),
      ),
    );
  }
}

class NdMenuItem extends StatelessWidget {
  const NdMenuItem(
    this.label, {
    super.key,
    this.onPressed,
    this.icon,
    this.selected,
    this.hint,
    this.danger = false,
    this.toggle,
    this.trailingIcon,
  });

  final String label;
  final VoidCallback? onPressed;
  final IconData? icon, trailingIcon;
  final bool? selected, toggle;
  final String? hint;
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final pane = _MenuScope.of(context);
    final content = MouseRegion(
      onEnter: (_) => pane?._hover(null),
      onExit: (_) => pane?._cancelHover(),
      child: _MenuRow(
        label: label,
        icon: icon,
        trailingIcon: trailingIcon,
        selected: selected,
        toggle: toggle,
        danger: danger,
        onPressed: onPressed == null
            ? null
            : () {
                if (toggle == null) pane?._root._close();
                onPressed!();
              },
        onKeyEvent: (_, event) {
          if (event is KeyDownEvent &&
              event.logicalKey == LogicalKeyboardKey.arrowLeft &&
              pane?.widget.parent != null) {
            pane!._close();
            return KeyEventResult.handled;
          }
          return KeyEventResult.ignored;
        },
      ),
    );
    return hint == null ? content : Tooltip(message: hint, child: content);
  }
}

const menuDivider = Divider(
  height: NdSpace.sm,
  indent: NdSpace.xs,
  endIndent: NdSpace.xs,
);

class _MenuRow extends StatelessWidget {
  const _MenuRow({
    required this.label,
    required this.onPressed,
    this.onKeyEvent,
    this.icon,
    this.trailingIcon,
    this.value,
    this.expanded,
    this.selected,
    this.toggle,
    this.danger = false,
  });

  final String label;
  final VoidCallback? onPressed;
  final FocusOnKeyEventCallback? onKeyEvent;
  final IconData? icon, trailingIcon;
  final String? value;
  final bool? expanded, selected, toggle;
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return NdTappable(
      onPressed: onPressed,
      onKeyEvent: onKeyEvent,
      expanded: expanded,
      selected: selected,
      toggled: toggle,
      builder: (context, states) {
        final highlighted = states.contains(WidgetState.hovered);
        final ink = selected == true
            ? p.accentText
            : onPressed == null
            ? p.textMuted
            : danger
            ? p.dangerText
            : p.text;
        return ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 32),
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: selected == true || expanded == true
                  ? p.accentSoft
                  : highlighted
                  ? p.bgHover
                  : NexDeskPalette.clear,
              borderRadius: BorderRadius.circular(NdRadius.md),
              border: Border.all(
                color: states.contains(WidgetState.focused)
                    ? p.borderFocus
                    : NexDeskPalette.clear,
              ),
            ),
            child: Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: NdSpace.sm,
                vertical: NdSpace.xs,
              ),
              child: LayoutBuilder(
                builder: (context, constraints) => Row(
                  spacing: NdSpace.xs,
                  children: [
                    if (selected != null)
                      SizedBox(
                        width: 16,
                        child: selected!
                            ? Icon(Icons.check, size: 15, color: ink)
                            : null,
                      )
                    else if (icon != null)
                      Icon(icon, size: 16, color: ink),
                    Expanded(
                      child: Text(
                        label,
                        style: NdTextStyle.label.copyWith(color: ink),
                      ),
                    ),
                    if (value case final current?)
                      ConstrainedBox(
                        constraints: BoxConstraints(
                          maxWidth: constraints.maxWidth * .48,
                        ),
                        child: Text(
                          current,
                          textAlign: TextAlign.end,
                          style: NdTextStyle.caption
                              .merge(NdTextStyle.tnum)
                              .copyWith(color: p.textSecondary),
                        ),
                      ),
                    if (expanded != null)
                      Icon(Icons.chevron_right, size: 16, color: ink),
                    if (trailingIcon != null)
                      Icon(trailingIcon, size: 16, color: ink),
                    if (toggle case final enabled?)
                      ExcludeFocus(
                        child: ExcludeSemantics(
                          child: IgnorePointer(
                            child: NdSwitch(
                              label: label,
                              value: enabled,
                              onChanged: onPressed == null ? null : (_) {},
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

class _MenuScope extends InheritedWidget {
  const _MenuScope(this.popup, {required super.child});

  final _MenuPopupState popup;

  static _MenuPopupState? of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<_MenuScope>()?.popup;

  @override
  bool updateShouldNotify(_MenuScope oldWidget) => oldWidget.popup != popup;
}

class _MenuPopup extends StatefulWidget {
  const _MenuPopup({
    required this.anchor,
    required this.items,
    required this.width,
    required this.maxHeight,
    required this.offset,
    this.parent,
    this.controller,
    this.onOpenChanged,
  });

  final Widget Function(NdMenuController) anchor;
  final List<Widget> items;
  final double width, maxHeight;
  final Offset offset;
  final _MenuPopupState? parent;
  final NdMenuController? controller;
  final ValueChanged<bool>? onOpenChanged;

  @override
  State<_MenuPopup> createState() => _MenuPopupState();
}

class _MenuPopupState extends State<_MenuPopup>
    with SingleTickerProviderStateMixin {
  final _internal = NdMenuController();
  final _portal = OverlayPortalController();
  final _scope = FocusScopeNode(debugLabel: 'Twinsill menu');
  final _tapGroup = Object();
  late final AnimationController _animation;
  late final CurvedAnimation _progress;
  _MenuPopupState? _child;
  FocusNode? _previousFocus;
  Timer? _hoverTimer;
  Rect? _anchorBounds;
  bool _open = false;
  bool _consumeEscape = false;

  _MenuPopupState get _root => widget.parent?._root ?? this;
  NdMenuController get _controller => widget.controller ?? _internal;

  @override
  void initState() {
    super.initState();
    _controller._popup = this;
    _animation = AnimationController(vsync: this, duration: NdMotion.feedback)
      ..addStatusListener((status) {
        if (status == AnimationStatus.dismissed && !_open) _portal.hide();
      });
    _progress = CurvedAnimation(parent: _animation, curve: NdMotion.slide);
    if (widget.parent == null) {
      FocusManager.instance.addEarlyKeyEventHandler(_escape);
    }
  }

  @override
  void didUpdateWidget(_MenuPopup oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.controller != widget.controller) {
      (oldWidget.controller ?? _internal)._popup = null;
      _controller._popup = this;
    }
  }

  @override
  void dispose() {
    if (widget.parent == null) {
      FocusManager.instance.removeEarlyKeyEventHandler(_escape);
    }
    _cancelHover();
    _forgetChild();
    _controller._popup = null;
    _progress.dispose();
    _animation.dispose();
    _scope.dispose();
    super.dispose();
  }

  void _forgetChild() {
    final parent = widget.parent;
    if (parent?._child == this) parent!._child = null;
  }

  void _show({bool focus = true}) {
    final parent = widget.parent;
    if (!mounted || parent?._open == false) return;
    if (!_open) {
      parent?._cancelHover();
      parent?._child?._close(restoreFocus: false);
      if (parent != null) parent._child = this;
      _previousFocus = FocusManager.instance.primaryFocus;
      setState(() => _open = true);
      _portal.show();
      _animation.forward();
      widget.onOpenChanged?.call(true);
    }
    if (focus) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _open) _scope.requestFocus();
      });
    }
  }

  void _close({bool restoreFocus = true}) {
    if (!_open) return;
    _cancelHover();
    _child?._close(restoreFocus: false);
    _forgetChild();
    final previous = _previousFocus;
    _previousFocus = null;
    final hadFocus = _scope.hasFocus;
    setState(() => _open = false);
    _animation.reverse();
    widget.onOpenChanged?.call(false);
    if (restoreFocus && hadFocus && previous?.context != null) {
      previous!.requestFocus();
    }
  }

  void _cancelHover() {
    _hoverTimer?.cancel();
    _hoverTimer = null;
  }

  void _hover(_MenuPopupState? child) {
    _cancelHover();
    if (!_open || child == _child) return;
    // Leave the open branch available while the pointer crosses the gutter
    // or briefly passes another row diagonally into its submenu.
    _hoverTimer = Timer(Duration(milliseconds: _child == null ? 130 : 240), () {
      if (!mounted || !_open) return;
      if (child == null) {
        _child?._close();
      } else {
        child._show(focus: false);
      }
    });
  }

  KeyEventResult _escape(KeyEvent event) {
    if (event.logicalKey != LogicalKeyboardKey.escape) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent) {
      _consumeEscape = _open;
      if (_open) {
        var leaf = this;
        while (leaf._child != null) {
          leaf = leaf._child!;
        }
        leaf._close();
      }
    }
    final consume = _consumeEscape;
    if (event is KeyUpEvent) _consumeEscape = false;
    return consume ? KeyEventResult.handled : KeyEventResult.ignored;
  }

  KeyEventResult _navigate(FocusNode _, KeyEvent event) {
    if (event is KeyDownEvent || event is KeyRepeatEvent) {
      if (event.logicalKey == LogicalKeyboardKey.arrowDown) {
        _scope.nextFocus();
        return KeyEventResult.handled;
      }
      if (event.logicalKey == LogicalKeyboardKey.arrowUp) {
        _scope.previousFocus();
        return KeyEventResult.handled;
      }
    }
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) => OverlayPortal.overlayChildLayoutBuilder(
    controller: _portal,
    overlayChildBuilder: _panel,
    child: TapRegion(
      groupId: _root._tapGroup,
      consumeOutsideTaps: _open && widget.parent == null,
      onTapOutside: _open && widget.parent == null ? (_) => _close() : null,
      child: widget.anchor(_controller),
    ),
  );

  Widget _panel(BuildContext context, OverlayChildLayoutInfo info) {
    final p = context.nd;
    final anchor = MatrixUtils.transformRect(
      info.childPaintTransform,
      Offset.zero & info.childSize,
    );
    _anchorBounds = anchor;
    final viewport = (Offset.zero & info.overlaySize).deflate(NdSpace.sm);
    if (!viewport.overlaps(anchor)) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _open) _close();
      });
      return const SizedBox.shrink();
    }
    final ancestors = <Rect>[];
    for (
      var parent = widget.parent;
      parent != null;
      parent = parent.widget.parent
    ) {
      if (parent._anchorBounds case final bounds?) ancestors.add(bounds);
    }
    return CustomSingleChildLayout(
      delegate: _MenuPlacement(
        anchor: anchor,
        viewport: viewport,
        width: math.min(widget.width, viewport.width),
        maxHeight: widget.maxHeight,
        offset: widget.offset,
        nested: widget.parent != null,
        ancestors: ancestors,
      ),
      child: IgnorePointer(
        ignoring: !_open,
        child: ExcludeFocus(
          excluding: !_open,
          child: FadeTransition(
            opacity: _progress,
            child: ScaleTransition(
              scale: Tween(begin: .97, end: 1.0).animate(_progress),
              alignment: Alignment.topLeft,
              child: TapRegion(
                groupId: _root._tapGroup,
                child: MouseRegion(
                  onEnter: (_) => widget.parent?._cancelHover(),
                  child: DecoratedBox(
                    key: const ValueKey('nd-menu-panel'),
                    decoration: BoxDecoration(
                      color: p.bgElevated,
                      border: Border.all(color: p.borderStrong),
                      borderRadius: BorderRadius.circular(NdRadius.lg),
                      boxShadow: [
                        BoxShadow(
                          color: p.shadow,
                          blurRadius: 12,
                          offset: const Offset(0, 4),
                        ),
                      ],
                    ),
                    child: FocusScope(
                      node: _scope,
                      onKeyEvent: _navigate,
                      child: _MenuScope(
                        this,
                        child: Padding(
                          padding: const EdgeInsets.all(NexDeskPalette.line),
                          child: ClipRRect(
                            borderRadius: BorderRadius.circular(
                              NdRadius.lg - NexDeskPalette.line,
                            ),
                            child: SingleChildScrollView(
                              primary: false,
                              padding: const EdgeInsets.all(NdSpace.xs),
                              child: Column(
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: CrossAxisAlignment.stretch,
                                children: widget.items,
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _MenuPlacement extends SingleChildLayoutDelegate {
  _MenuPlacement({
    required this.anchor,
    required this.viewport,
    required this.width,
    required this.maxHeight,
    required this.offset,
    required this.nested,
    required this.ancestors,
  });

  static const _panelInset = NdSpace.xs + NexDeskPalette.line;
  final Rect anchor, viewport;
  final double width, maxHeight;
  final Offset offset;
  final bool nested;
  final List<Rect> ancestors;

  double get _right => anchor.right + _panelInset + offset.dy;
  double get _left => anchor.left - _panelInset - offset.dy - width;
  bool get _fitsRight => nested && _right + width <= viewport.right;
  bool get _fitsLeft => nested && _left >= viewport.left;
  bool get _beside => _fitsRight || _fitsLeft;

  late final double _x = _fitsRight
      ? _right
      : _fitsLeft
      ? _left
      : (anchor.left + offset.dx).clamp(viewport.left, viewport.right - width);
  late final List<Rect> _regions = _availableRegions();

  List<Rect> _availableRegions() {
    // A nested fallback may cross a root trigger even when it clears its own
    // row. Subtract those anchors from the vertical space before sizing it.
    final top = viewport.top;
    final bottom = viewport.bottom;
    var regions = [Rect.fromLTRB(_x, top, _x + width, bottom)];
    for (final barrier in [
      for (final ancestor in ancestors)
        if (ancestor.left < _x + width && ancestor.right > _x) ancestor,
      if (!_beside) anchor,
    ]) {
      final before = barrier.top - offset.dy;
      final after = barrier.bottom + offset.dy;
      regions = [
        for (final region in regions) ...[
          if (before > region.top)
            Rect.fromLTRB(
              _x,
              region.top,
              _x + width,
              math.min(before, region.bottom),
            ),
          if (after < region.bottom)
            Rect.fromLTRB(
              _x,
              math.max(after, region.top),
              _x + width,
              region.bottom,
            ),
        ],
      ];
    }
    return regions;
  }

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) =>
      BoxConstraints(
        minWidth: width,
        maxWidth: width,
        maxHeight: _regions.fold<double>(
          0,
          (height, region) =>
              math.min(maxHeight, math.max(height, region.height)),
        ),
      );

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    final fit = _regions.where((region) => region.height >= childSize.height);
    if (_beside) {
      final preferred = anchor.top;
      final tops = fit.map(
        (region) =>
            preferred.clamp(region.top, region.bottom - childSize.height),
      );
      final nearest = tops.fold<double?>(
        null,
        (nearest, top) =>
            nearest == null ||
                (top - preferred).abs() < (nearest - preferred).abs()
            ? top
            : nearest,
      );
      return Offset(_x, nearest ?? viewport.top);
    }
    final below = fit
        .where((region) => region.top >= anchor.bottom)
        .firstOrNull;
    if (below != null) return Offset(_x, below.top);
    final above = fit.lastOrNull;
    return Offset(
      _x,
      above == null ? viewport.top : above.bottom - childSize.height,
    );
  }

  @override
  bool shouldRelayout(_MenuPlacement old) =>
      anchor != old.anchor ||
      viewport != old.viewport ||
      width != old.width ||
      maxHeight != old.maxHeight ||
      offset != old.offset ||
      nested != old.nested ||
      !listEquals(ancestors, old.ancestors);
}
