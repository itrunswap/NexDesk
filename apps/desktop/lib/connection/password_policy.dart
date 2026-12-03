enum ConnectionPasswordMode {
  temporary('temp_only', '仅使用临时密码', '临时密码'),
  security('security_only', '仅使用安全密码', '安全密码'),
  both('temp_and_security', '使用临时密码和安全密码', '双密码');

  const ConnectionPasswordMode(this.key, this.label, this.shortLabel);

  final String key, label, shortLabel;

  static ConnectionPasswordMode fromKey(Object? key) =>
      values.where((mode) => mode.key == key).firstOrNull ?? temporary;
}

bool isTemporaryPassword(String value) =>
    value.length == 6 && RegExp(r'^[A-Za-z0-9]{6}$').hasMatch(value);

bool isSecurityPassword(String value) =>
    value.length >= 6 &&
    value.length <= 24 &&
    value.codeUnits.every((unit) => unit >= 0x21 && unit <= 0x7e);
