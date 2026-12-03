part of 'settings_page.dart';

class _SettingsGroup extends StatelessWidget {
  const _SettingsGroup({
    required this.title,
    required this.description,
    required this.rows,
  });
  final String title, description;
  final List<Widget> rows;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 24),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(title, style: Theme.of(context).textTheme.titleMedium),
        const SizedBox(height: 3),
        Text(description, style: Theme.of(context).textTheme.bodySmall),
        const SizedBox(height: 10),
        WorkspaceCard(
          padding: const EdgeInsets.symmetric(horizontal: 22, vertical: 4),
          child: Column(
            children: [
              for (final (index, row) in rows.indexed) ...[
                if (index != 0) const Divider(height: 1),
                row,
              ],
            ],
          ),
        ),
      ],
    ),
  );
}

class _SettingRow extends StatelessWidget {
  const _SettingRow({
    required this.title,
    required this.description,
    required this.control,
    this.tag,
  });
  final String title, description;
  final Widget control;
  final String? tag;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 16),
    child: LayoutBuilder(
      builder: (context, size) {
        final text = Theme.of(context).textTheme;
        final label = Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 8,
              runSpacing: 5,
              children: [
                Text(title, style: text.labelLarge?.copyWith(fontSize: 14)),
                if (tag case final value?) PillBadge(value),
              ],
            ),
            const SizedBox(height: 4),
            Text(description, style: text.bodySmall),
          ],
        );
        return size.maxWidth < 362
            ? Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [label, const SizedBox(height: 10), control],
              )
            : Row(
                children: [
                  Expanded(child: label),
                  const SizedBox(width: 20),
                  control,
                ],
              );
      },
    ),
  );
}

class _PreferenceSelect<T> extends StatelessWidget {
  const _PreferenceSelect({
    required this.value,
    required this.options,
    required this.onChanged,
  });
  final T value;
  final Map<T, String> options;
  final ValueChanged<T?>? onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Container(
      width: 214,
      height: 38,
      padding: const EdgeInsets.symmetric(horizontal: 12),
      decoration: BoxDecoration(
        color: colors.surfaceContainer,
        border: Border.all(color: colors.outlineVariant),
        borderRadius: BorderRadius.circular(10),
      ),
      child: DropdownButtonHideUnderline(
        child: DropdownButton<T>(
          isExpanded: true,
          value: value,
          style: Theme.of(context).textTheme.bodyMedium?.copyWith(fontSize: 13),
          dropdownColor: colors.surface,
          iconSize: 18,
          borderRadius: BorderRadius.circular(10),
          items: [
            for (final item in options.entries)
              DropdownMenuItem(
                value: item.key,
                child: Text(item.value, overflow: TextOverflow.ellipsis),
              ),
          ],
          onChanged: onChanged,
        ),
      ),
    );
  }
}

class _VerificationModes extends StatelessWidget {
  const _VerificationModes(this.host);
  final HostController? host;

  @override
  Widget build(BuildContext context) => Column(
    children: [
      for (final directory in [true, false])
        ListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(directory ? '设备 ID' : '局域网直连'),
          subtitle: Text(
            host?.hasSecurityPassword(directory) == true
                ? '已设置安全密码'
                : '尚未设置安全密码',
          ),
          trailing: ConnectionModeMenu(host: host, directory: directory),
        ),
    ],
  );
}

class _PercentSlider extends StatefulWidget {
  const _PercentSlider({
    required this.value,
    required this.min,
    required this.max,
    required this.onChanged,
  });
  final int value, min, max;
  final ValueChanged<int>? onChanged;

  @override
  State<_PercentSlider> createState() => _PercentSliderState();
}

class _PercentSliderState extends State<_PercentSlider> {
  double? _value;

  @override
  Widget build(BuildContext context) {
    final value = _value ?? widget.value.toDouble();
    return SizedBox(
      width: 230,
      child: Row(
        children: [
          Expanded(
            child: Slider(
              min: widget.min.toDouble(),
              max: widget.max.toDouble(),
              divisions: (widget.max - widget.min) ~/ 10,
              value: value,
              onChanged: widget.onChanged == null
                  ? null
                  : (next) => setState(() => _value = next),
              onChangeEnd: widget.onChanged == null
                  ? null
                  : (next) {
                      setState(() => _value = null);
                      widget.onChanged!(next.round());
                    },
            ),
          ),
          Text(
            '${value.round()}%',
            style: Theme.of(context).textTheme.labelMedium,
          ),
        ],
      ),
    );
  }
}
