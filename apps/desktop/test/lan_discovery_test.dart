import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/devices/devices_page.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/devices/lan_discovery.dart';
import 'package:twinsill_desktop/ui/brand.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';

const _peer = {
  'address': '192.168.70.45',
  'port': 53983,
  'label': 'NexDesk-00123456',
  'os': 'linux',
  'version': '0.1.13',
};

Map<String, Object?> _ready(List<Map<String, Object?>> peers) => {
  'status': 'ready',
  'devices': peers,
};

void main() {
  test('keeps legacy discovery labels and shows the current brand', () {
    expect(twinsillLanLabel('NexDesk-00123456'), 'Twinsill-00123456');
    expect(twinsillLanLabel('Twinsill-AABBCCDD'), 'Twinsill-AABBCCDD');
    expect(twinsillLanLabel('NexDesk-not-a-device'), isNull);
  });
  testWidgets(
    'only discovers while visible and removes a receiver after a missed refresh',
    (tester) async {
      var calls = 0;
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      final discovery = LanDiscovery(() async {
        calls++;
        return _ready(
          calls == 1
              ? [
                  _peer,
                  _peer,
                  {..._peer, 'port': -1},
                ]
              : [],
        );
      });
      addTearDown(discovery.dispose);
      discovery.configure(showing: false, enabled: true);
      await tester.pump(LanDiscovery.interval);
      expect(calls, 0);
      discovery.configure(showing: true, enabled: true);
      await tester.pump();
      expect(discovery.devices.single.endpoint, '192.168.70.45:53983');
      expect(discovery.state, LanDiscoveryState.ready);
      await tester.pump(LanDiscovery.interval);
      expect(calls, 2);
      expect(discovery.devices, isEmpty);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      await tester.pump(LanDiscovery.interval);
      expect(calls, 2);
      discovery.configure(showing: false, enabled: true);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump(LanDiscovery.interval);
      expect(calls, 2);
    },
  );

  testWidgets(
    'discards an outstanding scan after a network or setting change',
    (tester) async {
      final scans = <Completer<Object?>>[];
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      final discovery = LanDiscovery(() {
        final result = Completer<Object?>();
        scans.add(result);
        return result.future;
      });
      addTearDown(discovery.dispose);
      discovery.configure(showing: true, enabled: true, network: 'network-a');
      discovery.configure(showing: true, enabled: true, network: 'network-b');
      scans[0].complete(_ready([_peer]));
      await tester.pump();
      expect(discovery.devices, isEmpty);
      expect(discovery.scanning, isTrue);
      scans[1].complete(
        _ready([
          {..._peer, 'address': '10.2.0.5'},
        ]),
      );
      await tester.pump();
      expect(discovery.devices.single.address, '10.2.0.5');
      discovery.configure(showing: true, enabled: false, network: 'network-b');
      expect(discovery.state, LanDiscoveryState.disabled);
      expect(discovery.devices, isEmpty);
      await tester.pump(LanDiscovery.interval);
      expect(scans, hasLength(2));
    },
  );

  testWidgets(
    'moves a discovered recent device into My Devices without duplicating its selection',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(1200, 710));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      final first = DiscoveredLanDevice.fromJson(_peer)!;
      final second = DiscoveredLanDevice.fromJson({
        ..._peer,
        'address': '192.168.70.89',
        'label': 'NexDesk-AABBCCDD',
      })!;
      RecentDevice? selected;
      const recorded = RecentDevice(
        endpoint: '192.168.70.45:53983',
        address: '192.168.70.45',
        port: 53983,
        label: '办公室主机',
        group: '办公室',
        remembered: true,
      );
      Widget page(List<DiscoveredLanDevice> discovered) => MaterialApp(
        theme: nexdeskTheme(Brightness.light),
        home: Scaffold(
          body: DevicesPage(
            host: null,
            devices: const [recorded, recorded],
            discovered: discovered,
            presence: (_) => null,
            onAdd: () {},
            onConnect: (device, _) => selected = device,
            onAction: (_, _) {},
          ),
        ),
      );
      await tester.pumpWidget(page([second]));
      final list = find.byKey(const PageStorageKey('device-list'));
      final officeRow = find.descendant(of: list, matching: find.text('办公室主机'));
      expect(officeRow, findsOneWidget);
      expect(find.text('最近连接'), findsOneWidget);
      final idleStyle = tester.widget<Text>(officeRow).style;
      await tester.tap(officeRow);
      await tester.pumpAndSettle();
      expect(tester.widget<Text>(officeRow).style, idleStyle);
      expect(idleStyle!.fontWeight, FontWeight.w400);

      await tester.pumpWidget(page([first, second]));
      final selectedRows = find.descendant(
        of: list,
        matching: find.byWidgetPredicate(
          (widget) => widget is Semantics && widget.properties.selected == true,
        ),
      );
      expect(selectedRows, findsOneWidget);
      expect(
        find.descendant(of: selectedRows, matching: officeRow),
        findsOneWidget,
      );
      expect(officeRow, findsOneWidget);
      expect(find.text('最近连接'), findsNothing);
      expect(find.text('NexDesk-00123456'), findsNothing);
      expect(find.text('办公室'), findsOneWidget);
      expect(find.text('Linux'), findsOneWidget);
      await tester.tap(find.widgetWithText(NdButton, '远程控制'));
      expect(selected, same(recorded));

      await tester.tap(find.text(second.label));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(NdButton, '仅观看'));
      expect(selected?.address, second.address);
      expect(selected?.port, second.port);
      expect(selected?.remembered, isFalse);
      expect(selected?.connectedAt, isNull);
    },
  );
}
