import 'dart:math' as math;

import 'package:flutter/material.dart';

enum NdGlyph {
  wall,
  desktop,
  link,
  transfer,
  settings,
  feedback,
  windows,
  laptop,
  terminal,
  search,
  add,
  lan,
  copy,
  paste,
  eye,
  eyeOff,
  refresh,
  mouse,
  folder,
  external,
  check,
  chevronDown,
  minimize,
  maximize,
  restore,
  close,
}

class NdIcon extends StatelessWidget {
  const NdIcon(
    this.glyph, {
    super.key,
    this.size,
    this.color,
    this.filled = false,
  });

  final NdGlyph glyph;
  final double? size;
  final Color? color;
  final bool filled;

  @override
  Widget build(BuildContext context) {
    final theme = IconTheme.of(context);
    return SizedBox.square(
      dimension: size ?? theme.size ?? 24,
      child: CustomPaint(
        painter: _GlyphPainter(
          glyph,
          color ?? theme.color ?? Theme.of(context).colorScheme.onSurface,
          filled,
        ),
      ),
    );
  }
}

class _GlyphPainter extends CustomPainter {
  const _GlyphPainter(this.glyph, this.color, this.filled);

  final NdGlyph glyph;
  final Color color;
  final bool filled;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.save();
    canvas.scale(size.width / 24, size.height / 24);
    final ink = Paint()..color = color;
    final pen = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;

    void line(double x, double y, double endX, double endY) =>
        canvas.drawLine(Offset(x, y), Offset(endX, endY), pen);
    RRect rounded(double x, double y, double w, double h, double radius) =>
        RRect.fromRectAndRadius(
          Rect.fromLTWH(x, y, w, h),
          Radius.circular(radius),
        );
    void box(double x, double y, double w, double h, double radius) =>
        canvas.drawRRect(rounded(x, y, w, h, radius), filled ? ink : pen);
    void path(List<Offset> points, {bool solid = false, bool closed = false}) {
      final shape = Path()..addPolygon(points, closed || solid);
      canvas.drawPath(shape, solid ? ink : pen);
    }

    switch (glyph) {
      case NdGlyph.wall:
        for (final x in [3.0, 13.0]) {
          for (final y in [3.0, 13.0]) {
            box(x, y, 8, 8, 1.5);
          }
        }
      case NdGlyph.desktop:
        box(3, 4, 18, 13, 2);
        line(12, 17, 12, 20);
        line(8, 20, 16, 20);
      case NdGlyph.link:
        canvas.translate(12, 12);
        canvas.rotate(-math.pi / 4);
        box(-10, -3.5, 9, 7, 3.5);
        box(1, -3.5, 9, 7, 3.5);
        line(-3, 0, 3, 0);
      case NdGlyph.transfer:
        if (filled) {
          path(const [
            Offset(3, 7),
            Offset(15, 7),
            Offset(15, 4),
            Offset(21, 8.5),
            Offset(15, 13),
            Offset(15, 10),
            Offset(3, 10),
          ], solid: true);
          path(const [
            Offset(21, 14),
            Offset(9, 14),
            Offset(9, 11),
            Offset(3, 15.5),
            Offset(9, 20),
            Offset(9, 17),
            Offset(21, 17),
          ], solid: true);
        } else {
          line(3, 8, 21, 8);
          path(const [Offset(17, 4), Offset(21, 8), Offset(17, 12)]);
          line(21, 16, 3, 16);
          path(const [Offset(7, 12), Offset(3, 16), Offset(7, 20)]);
        }
      case NdGlyph.settings:
        final points = List<Offset>.generate(32, (index) {
          final angle = index * math.pi / 16 - math.pi / 2;
          final radius = index % 4 == 0 || index % 4 == 3 ? 8.0 : 10.0;
          return Offset(
            12 + math.cos(angle) * radius,
            12 + math.sin(angle) * radius,
          );
        });
        final gear = Path()
          ..fillType = PathFillType.evenOdd
          ..addPolygon(points, true)
          ..addOval(Rect.fromCircle(center: const Offset(12, 12), radius: 3.2));
        canvas.drawPath(gear, filled ? ink : pen);
      case NdGlyph.feedback:
        final bubble = Path()
          ..moveTo(6, 4)
          ..lineTo(18, 4)
          ..quadraticBezierTo(21, 4, 21, 7)
          ..lineTo(21, 15)
          ..quadraticBezierTo(21, 18, 18, 18)
          ..lineTo(11, 18)
          ..lineTo(5, 21)
          ..lineTo(5, 18)
          ..quadraticBezierTo(3, 18, 3, 15)
          ..lineTo(3, 7)
          ..quadraticBezierTo(3, 4, 6, 4)
          ..close();
        if (filled) {
          bubble.fillType = PathFillType.evenOdd;
          bubble.addRRect(rounded(7, 8, 10, 1.5, .75));
          bubble.addRRect(rounded(7, 12, 7, 1.5, .75));
          canvas.drawPath(bubble, ink);
        } else {
          canvas.drawPath(bubble, pen);
          line(7, 9, 17, 9);
          line(7, 13, 14, 13);
        }
      case NdGlyph.windows:
        for (final x in [4.0, 12.6]) {
          for (final y in [4.0, 12.6]) {
            canvas.drawRRect(rounded(x, y, 7.4, 7.4, .75), ink);
          }
        }
      case NdGlyph.laptop:
        box(4.5, 4.5, 15, 12, 1.6);
        path(const [
          Offset(4.5, 16.5),
          Offset(2.5, 19.5),
          Offset(21.5, 19.5),
          Offset(19.5, 16.5),
        ]);
      case NdGlyph.terminal:
        box(3, 4.5, 18, 15, 2);
        path(const [Offset(7, 9), Offset(10, 12), Offset(7, 15)]);
        line(12.5, 15, 17, 15);
      case NdGlyph.search:
        canvas.drawCircle(const Offset(10, 10), 5.5, pen);
        line(14, 14, 20, 20);
      case NdGlyph.add:
        line(5, 12, 19, 12);
        line(12, 5, 12, 19);
      case NdGlyph.lan:
        box(9, 3, 6, 5, 1);
        box(3, 16, 6, 5, 1);
        box(15, 16, 6, 5, 1);
        line(12, 8, 12, 12);
        path(const [
          Offset(6, 16),
          Offset(6, 12),
          Offset(18, 12),
          Offset(18, 16),
        ]);
      case NdGlyph.copy:
        box(8, 8, 12, 12, 2);
        final back = Path()
          ..moveTo(16, 5)
          ..quadraticBezierTo(16, 3.5, 14, 3.5)
          ..lineTo(5.5, 3.5)
          ..quadraticBezierTo(3.5, 3.5, 3.5, 5.5)
          ..lineTo(3.5, 14)
          ..quadraticBezierTo(3.5, 16, 5, 16);
        canvas.drawPath(back, pen);
      case NdGlyph.paste:
        box(5, 5, 14, 16, 2);
        box(9, 3, 6, 4, 1);
      case NdGlyph.eye || NdGlyph.eyeOff:
        final eye = Path()
          ..moveTo(2.5, 12)
          ..quadraticBezierTo(12, -.5, 21.5, 12)
          ..quadraticBezierTo(12, 24.5, 2.5, 12)
          ..close();
        canvas.drawPath(eye, pen);
        canvas.drawCircle(const Offset(12, 12), 3, pen);
        if (glyph == NdGlyph.eyeOff) line(4, 4, 20, 20);
      case NdGlyph.refresh:
        canvas.drawArc(const Rect.fromLTWH(4, 4, 16, 16), -.7, -5, false, pen);
        path(const [Offset(14, 5), Offset(20, 6), Offset(20, 11)]);
      case NdGlyph.mouse:
        box(6.5, 3, 11, 18, 5.5);
        line(12, 3.5, 12, 8.5);
      case NdGlyph.folder:
        path(const [
          Offset(3, 6),
          Offset(9.5, 6),
          Offset(12, 8.5),
          Offset(21, 8.5),
          Offset(21, 19),
          Offset(3, 19),
        ], closed: true);
      case NdGlyph.external:
        path(const [
          Offset(12, 5),
          Offset(5, 5),
          Offset(5, 19),
          Offset(19, 19),
          Offset(19, 12),
        ]);
        path(const [Offset(14, 4), Offset(20, 4), Offset(20, 10)]);
        line(20, 4, 11, 13);
      case NdGlyph.check:
        pen.strokeWidth = 2.8;
        path(const [Offset(4, 12), Offset(9.25, 17), Offset(20, 7)]);
      case NdGlyph.chevronDown:
        path(const [Offset(6, 9), Offset(12, 15), Offset(18, 9)]);
      case NdGlyph.minimize:
        line(6, 12, 18, 12);
      case NdGlyph.maximize:
        box(6, 6, 12, 12, 1);
      case NdGlyph.restore:
        box(5, 9, 10, 10, 1);
        path(const [
          Offset(9, 6),
          Offset(9, 5),
          Offset(19, 5),
          Offset(19, 15),
          Offset(18, 15),
        ]);
      case NdGlyph.close:
        line(6.5, 6.5, 17.5, 17.5);
        line(17.5, 6.5, 6.5, 17.5);
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _GlyphPainter oldDelegate) =>
      oldDelegate.glyph != glyph ||
      oldDelegate.color != color ||
      oldDelegate.filled != filled;
}
