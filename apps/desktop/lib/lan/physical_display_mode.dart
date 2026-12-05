import 'dart:ui' show Size;

final class PhysicalDisplayMode {
  const PhysicalDisplayMode(this.width, this.height, this.refresh);

  static PhysicalDisplayMode? parse(Object? json) {
    if (json
        case {
          'width': final int w,
          'height': final int h,
          'refresh_millihz': final int rate,
        }
        when w > 0 && h > 0 && rate >= 0) {
      return PhysicalDisplayMode(w, h, rate);
    }
    return null;
  }

  final int width, height, refresh;
  String get sizeLabel => '$width × $height';
  Map<String, int> toJson() => {
    'width': width,
    'height': height,
    'refresh_millihz': refresh,
  };

  static PhysicalDisplayMode? nearest(
    Iterable<PhysicalDisplayMode> choices,
    Size target, {
    PhysicalDisplayMode? current,
  }) {
    if (target.isEmpty) return null;
    PhysicalDisplayMode? best;
    var distance = double.infinity;
    for (final mode in choices) {
      final dx = (mode.width - target.width) / target.width;
      final dy = (mode.height - target.height) / target.height;
      final score = dx * dx + dy * dy;
      if (best == null ||
          score < distance ||
          score == distance &&
              (mode.refresh > best.refresh ||
                  mode.refresh == best.refresh && mode == current)) {
        best = mode;
        distance = score;
      }
    }
    return best;
  }

  @override
  bool operator ==(Object other) =>
      other is PhysicalDisplayMode &&
      width == other.width &&
      height == other.height &&
      refresh == other.refresh;

  @override
  int get hashCode => Object.hash(width, height, refresh);
}
