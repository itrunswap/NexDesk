part of 'nd_input.dart';

class NdSelect<T> extends StatefulWidget {
  const NdSelect({
    super.key,
    required this.value,
    required this.options,
    required this.onChanged,
    this.label,
    this.errorText,
    this.width,
    this.prefixIcon,
    this.suffix,
    this.mono = false,
  });

  final T value;
  final Map<T, String> options;
  final ValueChanged<T?>? onChanged;
  final String? label, errorText;
  final double? width;
  final IconData? prefixIcon;
  final Widget? suffix;
  final bool mono;

  @override
  State<NdSelect<T>> createState() => _NdSelectState<T>();
}

class _NdSelectState<T> extends State<NdSelect<T>>
    with SingleTickerProviderStateMixin {
  static const _optionHeight = 32.0;
  static const _maxPanelHeight = 300.0;
  static const _panelPadding = NdSpace.xs;

  final _focus = FocusNode();
  final _portal = OverlayPortalController();
  final _tapRegion = Object();
  final _scroll = ScrollController();
  late final AnimationController _animation;
  late final CurvedAnimation _progress;
  bool _open = false;
  int? _highlighted;

  bool get _enabled => widget.onChanged != null && widget.options.isNotEmpty;

  @override
  void initState() {
    super.initState();
    _animation = AnimationController(vsync: this, duration: NdMotion.feedback)
      ..addStatusListener((status) {
        if (status == AnimationStatus.dismissed && !_open) _portal.hide();
      });
    _progress = CurvedAnimation(parent: _animation, curve: NdMotion.ease);
  }

  @override
  void didUpdateWidget(NdSelect<T> oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_open && !_enabled) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_enabled) _close();
      });
    }
    if (_highlighted case final index? when index >= widget.options.length) {
      _highlighted = null;
    }
  }

  @override
  void dispose() {
    _progress.dispose();
    _animation.dispose();
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _toggle() {
    if (_open) {
      _close();
    } else {
      _show();
    }
  }

  void _show() {
    if (_open || !_enabled) return;
    setState(() {
      _open = true;
      _highlighted = null;
    });
    _portal.show();
    _animation.forward();
    _reveal(() => widget.options.keys.toList().indexOf(widget.value));
  }

  void _close() {
    if (!_open) return;
    setState(() => _open = false);
    _animation.reverse();
  }

  void _choose(T value) {
    if (!_open || !_enabled) return;
    _close();
    widget.onChanged?.call(value);
  }

  KeyEventResult _handleKey(FocusNode _, KeyEvent event) {
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.arrowDown ||
        key == LogicalKeyboardKey.arrowUp) {
      if (event is KeyDownEvent || event is KeyRepeatEvent) {
        final delta = key == LogicalKeyboardKey.arrowDown ? 1 : -1;
        final values = widget.options.keys.toList();
        final current = _highlighted ?? values.indexOf(widget.value);
        final next = current < 0
            ? (delta == 1 ? 0 : values.length - 1)
            : (current + (_open ? delta : 0)).clamp(0, values.length - 1);
        _show();
        setState(() => _highlighted = next);
        _reveal(() => _highlighted ?? -1);
      }
      return KeyEventResult.handled;
    }
    if (!_open || event is! KeyDownEvent) return KeyEventResult.ignored;
    if (key == LogicalKeyboardKey.escape) {
      _close();
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter ||
        key == LogicalKeyboardKey.space) {
      final values = widget.options.keys.toList();
      final index = _highlighted ?? values.indexOf(widget.value);
      _choose(values[index < 0 ? 0 : index]);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  void _reveal(int Function() index) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_open || !_scroll.hasClients) return;
      final row = index();
      if (row < 0) return;
      final position = _scroll.position;
      final start = _panelPadding + row * _optionHeight;
      final end = start + _optionHeight;
      final pixels = position.pixels;
      final target = start < pixels
          ? start
          : math.max(pixels, end - position.viewportDimension);
      if (target != pixels) {
        _scroll.jumpTo(target.clamp(0, position.maxScrollExtent).toDouble());
      }
    });
  }

  TextStyle _style(Color color) => NdTextStyle.body
      .merge(widget.mono ? NdTextStyle.mono : NdTextStyle.tnum)
      .copyWith(color: color);

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return SizedBox(
      width: widget.width,
      child: _FieldLayout(
        label: widget.label,
        error: widget.errorText,
        enabled: _enabled,
        child: OverlayPortal.overlayChildLayoutBuilder(
          controller: _portal,
          overlayChildBuilder: _buildPanel,
          child: TapRegion(
            groupId: _tapRegion,
            onTapOutside: _open ? (_) => _close() : null,
            child: NdTappable(
              semanticLabel: widget.label,
              focusNode: _focus,
              requestFocusOnTap: true,
              expanded: _open,
              onPressed: _enabled ? _toggle : null,
              onKeyEvent: _handleKey,
              onFocusChange: (focused) {
                if (!focused) _close();
              },
              builder: (context, states) => _FieldSurface(
                focused: states.contains(WidgetState.focused),
                hovered: states.contains(WidgetState.hovered),
                hasError: widget.errorText != null,
                child: Row(
                  spacing: NdSpace.sm,
                  children: [
                    if (widget.prefixIcon case final icon?)
                      Icon(icon, size: 16, color: p.textSecondary),
                    Expanded(
                      child: Text(
                        widget.options[widget.value] ?? '',
                        overflow: TextOverflow.ellipsis,
                        style: _style(p.text),
                      ),
                    ),
                    AnimatedRotation(
                      turns: _open ? .5 : 0,
                      duration: NdMotion.feedback,
                      curve: NdMotion.ease,
                      child: NdIcon(
                        NdGlyph.chevronDown,
                        size: 16,
                        color: p.textSecondary,
                      ),
                    ),
                    ?widget.suffix,
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildPanel(BuildContext context, OverlayChildLayoutInfo info) {
    final anchor = MatrixUtils.transformRect(
      info.childPaintTransform,
      Offset.zero & info.childSize,
    );
    final window = Offset.zero & info.overlaySize;
    const gap = NdSpace.xs;
    const margin = NdSpace.sm;
    if (!window.overlaps(anchor) || window.width <= 2 * margin) {
      return const SizedBox.shrink();
    }
    final entries = widget.options.entries.toList();
    final desiredHeight = math.min(
      _maxPanelHeight,
      entries.length * _optionHeight +
          2 * (_panelPadding + NexDeskPalette.line),
    );
    final below = window.bottom - anchor.bottom - gap - margin;
    final above = anchor.top - gap - margin;
    final flip = below < desiredHeight && above > below;
    final height = math.min(desiredHeight, flip ? above : below);
    if (height <= 2 * NexDeskPalette.line) return const SizedBox.shrink();
    final width = math.min(anchor.width, window.width - 2 * margin);
    final left = anchor.left
        .clamp(margin, window.width - margin - width)
        .toDouble();
    final p = context.nd;
    return Stack(
      children: [
        Positioned(
          left: left,
          top: flip ? anchor.top - gap - height : anchor.bottom + gap,
          width: width,
          height: height,
          child: IgnorePointer(
            ignoring: !_open || !_enabled,
            child: FadeTransition(
              opacity: _progress,
              child: SlideTransition(
                position: Tween<Offset>(
                  begin: Offset(0, (flip ? gap : -gap) / height),
                  end: Offset.zero,
                ).animate(_progress),
                child: ScaleTransition(
                  scale: Tween(begin: .97, end: 1.0).animate(_progress),
                  alignment: flip
                      ? Alignment.bottomCenter
                      : Alignment.topCenter,
                  child: TapRegion(
                    groupId: _tapRegion,
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        color: p.bgElevated,
                        border: Border.all(color: p.borderStrong),
                        borderRadius: BorderRadius.circular(NdRadius.md),
                        boxShadow: [
                          BoxShadow(
                            color: p.shadow,
                            blurRadius: 12,
                            offset: const Offset(0, 4),
                          ),
                        ],
                      ),
                      child: Padding(
                        padding: const EdgeInsets.all(NexDeskPalette.line),
                        child: ClipRRect(
                          borderRadius: BorderRadius.circular(
                            NdRadius.md - NexDeskPalette.line,
                          ),
                          child: ListView.builder(
                            controller: _scroll,
                            primary: false,
                            padding: const EdgeInsets.all(_panelPadding),
                            itemCount: entries.length,
                            itemExtent: _optionHeight,
                            itemBuilder: (context, index) =>
                                _buildOption(context, entries[index], index),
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
      ],
    );
  }

  Widget _buildOption(
    BuildContext context,
    MapEntry<T, String> entry,
    int index,
  ) {
    final p = context.nd;
    final selected = entry.key == widget.value;
    return NdTappable(
      key: ValueKey(entry.key),
      onPressed: () => _choose(entry.key),
      selected: selected,
      focusable: false,
      builder: (context, states) => AnimatedContainer(
        duration: NdMotion.feedback,
        curve: NdMotion.ease,
        padding: const EdgeInsets.symmetric(horizontal: NdSpace.sm),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(NdRadius.sm),
          color: index == _highlighted || states.contains(WidgetState.hovered)
              ? p.bgHover
              : selected
              ? p.accentSoft
              : NexDeskPalette.clear,
        ),
        child: Row(
          spacing: NdSpace.xs,
          children: [
            Expanded(
              child: Text(
                entry.value,
                style: _style(selected ? p.accentText : p.text),
                overflow: TextOverflow.ellipsis,
              ),
            ),
            if (selected) NdIcon(NdGlyph.check, size: 14, color: p.accentText),
          ],
        ),
      ),
    );
  }
}
