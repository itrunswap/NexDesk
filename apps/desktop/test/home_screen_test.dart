import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/main.dart';

void main() {
  testWidgets('stacks assist sections and aligns the 40px connection row', (
    tester,
  ) async {
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final local = find.byKey(const ValueKey('assist-local-card'));
    final remote = find.byKey(const ValueKey('assist-remote-card'));
    final connect = find.byKey(const ValueKey('assist-connect'));
    for (final size in [const Size(650, 620), const Size(1280, 740)]) {
      await tester.binding.setSurfaceSize(size);
      await tester.pumpWidget(TwinsillApp(validator: _RecordingValidator()));
      for (final mode in ['设备 ID', '局域网直连']) {
        await tester.tap(find.text(mode));
        await tester.pumpAndSettle();
        final localBounds = tester.getRect(local);
        final remoteBounds = tester.getRect(remote);
        expect(localBounds.width, remoteBounds.width);
        expect(localBounds.width, lessThanOrEqualTo(760));
        expect(localBounds.left, remoteBounds.left);
        expect(localBounds.bottom, lessThan(remoteBounds.top));
        final copy = find.byKey(const ValueKey('assist-copy'));
        expect(tester.getRect(copy).bottom, lessThan(remoteBounds.top));
        final input = find.byKey(
          ValueKey(mode == '设备 ID' ? 'assist-id' : 'assist-ip'),
        );
        expect(tester.getSize(connect).height, 40);
        expect(
          tester.getRect(input).right,
          lessThan(tester.getRect(connect).left),
        );
        expect(
          tester.getCenter(input).dy,
          closeTo(tester.getCenter(connect).dy, 1),
        );
        final button = tester.widget<NdButton>(connect);
        expect(button.onPressed, isNull);
        expect(button.keepAccentWhenDisabled, isTrue);
      }
    }
    expect(tester.takeException(), isNull);
  });

  testWidgets('preserves ID and LAN drafts while clearing the password', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(1120, 720));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final validator = _RecordingValidator();
    await tester.pumpWidget(TwinsillApp(validator: validator));

    final deviceId = find.byKey(const ValueKey('assist-id'));
    final lanAddress = find.byKey(const ValueKey('assist-ip'));
    final port = find.byKey(const ValueKey('assist-port'));
    final password = find.byKey(const ValueKey('assist-password'));
    final connect = find.byKey(const ValueKey('assist-connect'));

    await tester.enterText(deviceId, '012 345 678');
    await tester.enterText(password, 'Vk4jXY');
    await tester.pump();
    expect(validator.deviceIdInput, '012345678');
    expect(tester.widget<NdButton>(connect).onPressed, isNotNull);

    await tester.tap(find.text('局域网直连'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(password).controller!.text, isEmpty);
    await tester.enterText(lanAddress, '[fd00::20]');
    await tester.enterText(port, '0');
    await tester.enterText(password, 'Ab23qR');
    await tester.pump();
    expect(validator.lanInput, ('fd00::20', '0'));
    expect(tester.widget<NdButton>(connect).onPressed, isNull);

    await tester.enterText(port, '49313');
    await tester.pump();
    expect(tester.widget<NdButton>(connect).onPressed, isNotNull);
    await tester.tap(find.text('设备 ID'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(deviceId).controller!.text, '012 345 678');
    expect(tester.widget<TextField>(password).controller!.text, isEmpty);
    await tester.tap(find.text('局域网直连'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(lanAddress).controller!.text, '[fd00::20]');
    expect(tester.widget<TextField>(port).controller!.text, '49313');
  });

  testWidgets('shows an unavailable native core in a narrow window', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(340, 590));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(const TwinsillApp(validator: null));
    await tester.tap(find.text('局域网直连'));
    await tester.pumpAndSettle();

    final local = tester.getRect(
      find.byKey(const ValueKey('assist-local-card')),
    );
    final remote = tester.getRect(
      find.byKey(const ValueKey('assist-remote-card')),
    );
    expect(local.width, remote.width);
    expect(local.bottom, lessThan(remote.top));
    final button = find.byKey(const ValueKey('assist-connect'));
    await tester.ensureVisible(button);
    expect(tester.widget<NdButton>(button).onPressed, isNull);
    expect(find.byTooltip('远控核心不可用'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}

class _RecordingValidator implements TargetValidator {
  String? deviceIdInput;
  (String, String)? lanInput;

  @override
  int get defaultLanPort => 53980;

  @override
  TargetIssue? checkDeviceId(String id) {
    deviceIdInput = id;
    return id.length == 9 ? null : TargetIssue.deviceId;
  }

  @override
  TargetIssue? checkLan(String address, String port) {
    lanInput = (address, port);
    return int.tryParse(port) == 0 ? TargetIssue.port : null;
  }
}
