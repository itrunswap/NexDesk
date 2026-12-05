import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/lan/host_controller.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

void main() {
  final attempts = Platform.environment['NEXDESK_TEST_RECEIVER_ATTEMPTS'];
  test(
    'a receiver exit completes pending settings and exposes a safe diagnostic',
    () async {
      final native = NativeDesktop.tryLoad(NativePreview.tryLoad());
      expect(native, isNotNull);
      final host = HostController(native!, defaultDirectory: '');
      addTearDown(host.dispose);

      await host.initialize().timeout(const Duration(seconds: 4));

      expect(host.loading, isFalse);
      expect(host.issue, isNot(contains('private fixture path')));
      if (attempts == null) {
        expect(host.issue, '本机接收程序报告错误并退出（退出码 23）。');
        return;
      }

      expect(host.receiverExitStatus, '0xC0000005');
      expect(host.issue, contains('稍后将自动重试'));
      final paused = Completer<void>();
      host.addListener(() {
        if (!paused.isCompleted && host.issue?.contains('自动重试已暂停') == true) {
          paused.complete();
        }
      });
      await paused.future.timeout(const Duration(seconds: 19));
      await Future<void>.delayed(const Duration(seconds: 16));
      expect(await File(attempts).readAsLines(), hasLength(2));
      expect(host.issue, contains('自动重试已暂停'));

      expect(
        await host.saveSettings(host.settingsDraft),
        contains('0xC0000005'),
      );
      expect(await File(attempts).readAsLines(), hasLength(3));
    },
    timeout: const Timeout(Duration(seconds: 43)),
  );
}
