import 'package:flutter/widgets.dart';

const twinsillName = 'Twinsill';
const twinsillDisplayName = '邻窗 Twinsill';

final _discoveryLabel = RegExp(r'^(?:NexDesk|Twinsill)-([0-9A-F]{8})$');

/// The discovery wire label is shared with earlier clients.
String? twinsillLanLabel(Object? value) {
  if (value is! String) return null;
  final suffix = _discoveryLabel.firstMatch(value)?.group(1);
  return suffix == null ? null : '$twinsillName-$suffix';
}

class TwinsillMark extends StatelessWidget {
  const TwinsillMark({super.key, this.size = 32});

  final double size;

  @override
  Widget build(BuildContext context) => Image.asset(
    'assets/twinsill.png',
    width: size,
    height: size,
    excludeFromSemantics: true,
  );
}
