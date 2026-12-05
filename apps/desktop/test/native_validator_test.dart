import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';

void main() {
  const nativePath = String.fromEnvironment('NEXDESK_CORE_LIBRARY');

  test(
    'loads the real Rust ABI and checks connection inputs',
    () {
      final validator = RustTargetValidator.tryLoad();
      expect(validator, isNotNull);
      expect(validator!.defaultLanPort, 53980);
      expect(validator.checkDeviceId('012345678'), isNull);
      expect(validator.checkDeviceId('１２３４５６７８９'), TargetIssue.deviceId);
      expect(validator.checkDeviceId('012345678\u0000'), TargetIssue.deviceId);
      expect(
        validator.checkDeviceId(List.filled(129, '1').join()),
        TargetIssue.text,
      );
      expect(validator.checkLan('[2001:db8::20]', '53980'), isNull);
      expect(validator.checkLan('', '53980'), TargetIssue.address);
      expect(validator.checkLan('127.0.0.1', '65536'), TargetIssue.port);
    },
    skip: nativePath.isEmpty
        ? 'Set NEXDESK_CORE_LIBRARY to the built library.'
        : false,
  );
}
