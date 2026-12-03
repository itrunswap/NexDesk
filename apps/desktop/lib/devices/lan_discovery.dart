import 'dart:async';
import 'dart:io' show InternetAddress, InternetAddressType;

import 'package:flutter/widgets.dart';

import '../lan/native_desktop.dart';
import 'device_history.dart';

enum LanDiscoveryState {
  idle,
  scanning,
  ready,
  noInterface,
  unavailable,
  disabled,
}

final class DiscoveredLanDevice {
  const DiscoveredLanDevice(
    this.address,
    this.port,
    this.label,
    this.os,
    this.version,
  );

  final String address, label, os, version;
  final int port;

  static DiscoveredLanDevice? fromJson(Map item) {
    final address = item['address'];
    final port = item['port'];
    final label = item['label'];
    final os = item['os'];
    final version = item['version'];
    if (address is! String ||
        InternetAddress.tryParse(address)?.type != InternetAddressType.IPv4 ||
        port is! int ||
        port < 1 ||
        port > 65535 ||
        label is! String ||
        !RegExp(r'^NexDesk-[0-9A-F]{8}$').hasMatch(label) ||
        os is! String ||
        !const ['windows', 'macos', 'linux'].contains(os) ||
        version is! String ||
        !RegExp(r'^\d{1,5}\.\d{1,5}\.\d{1,5}$').hasMatch(version)) {
      return null;
    }
    return DiscoveredLanDevice(address, port, label, os, version);
  }

  SessionTarget get target => sessionTarget(null, address, port);
  String get endpoint => '$address:$port';
  String get system => switch (os) {
    'windows' => 'Windows',
    'macos' => 'macOS',
    'linux' => 'Linux',
    _ => '—',
  };

  RecentDevice asTarget() => RecentDevice(
    endpoint: endpoint,
    address: address,
    port: port,
    label: label,
    remembered: false,
  );
}

/// Maintains a snapshot only while the device list is visible.
final class LanDiscovery extends ChangeNotifier with WidgetsBindingObserver {
  LanDiscovery(this._scan) {
    final binding = WidgetsBinding.instance;
    _appVisible = _visible(binding.lifecycleState);
    binding.addObserver(this);
  }

  static const interval = Duration(seconds: 6);
  final Future<Object?> Function()? _scan;
  Timer? _timer;
  List<DiscoveredLanDevice> _devices = const [];
  int _generation = 0;
  bool _showing = false, _enabled = true, _disposed = false;
  late bool _appVisible;
  bool _scanning = false;
  String? _network;
  LanDiscoveryState _state = LanDiscoveryState.idle;

  List<DiscoveredLanDevice> get devices => _devices;
  LanDiscoveryState get state => _state;
  bool get scanning => _scanning;
  bool get _running =>
      _showing && _appVisible && _enabled && !_disposed && _scan != null;

  void configure({
    required bool showing,
    required bool enabled,
    String? network,
  }) {
    if (_disposed ||
        (_showing == showing && _enabled == enabled && _network == network)) {
      return;
    }
    _showing = showing;
    _enabled = enabled;
    _network = network;
    _restart();
  }

  void _restart() {
    _timer?.cancel();
    _timer = null;
    ++_generation;
    _devices = const [];
    _scanning = false;
    _state = !_enabled
        ? LanDiscoveryState.disabled
        : _scan == null
        ? LanDiscoveryState.unavailable
        : LanDiscoveryState.idle;
    if (_running) {
      _timer = Timer.periodic(interval, (_) => unawaited(refresh()));
      unawaited(refresh());
    } else {
      notifyListeners();
    }
  }

  Future<void> refresh() async {
    if (!_running || _scanning) return;
    _scanning = true;
    if (_state == LanDiscoveryState.idle) _state = LanDiscoveryState.scanning;
    final generation = _generation;
    notifyListeners();
    Object? reply;
    try {
      reply = await _scan!();
    } on StateError {
      // A native error is shown as a discovery failure. Existing history stays usable.
    }
    if (!_running || generation != _generation) return;
    final status = reply is Map ? reply['status'] : null;
    final found = reply is Map ? reply['devices'] : null;
    _state = switch (status) {
      'ready' when found is List => LanDiscoveryState.ready,
      'no_interface' => LanDiscoveryState.noInterface,
      'disabled' => LanDiscoveryState.disabled,
      _ => LanDiscoveryState.unavailable,
    };
    final byTarget = <SessionTarget, DiscoveredLanDevice>{};
    if (_state == LanDiscoveryState.ready && found is List) {
      for (final item in found.whereType<Map>().take(32)) {
        if (DiscoveredLanDevice.fromJson(item) case final device?) {
          byTarget.putIfAbsent(device.target, () => device);
        }
      }
    }
    _devices = List.unmodifiable(byTarget.values);
    _scanning = false;
    notifyListeners();
  }

  static bool _visible(AppLifecycleState? state) => switch (state) {
    AppLifecycleState.hidden ||
    AppLifecycleState.paused ||
    AppLifecycleState.detached => false,
    _ => true,
  };

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final visible = _visible(state);
    if (visible == _appVisible || _disposed) return;
    _appVisible = visible;
    _restart();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }
}
