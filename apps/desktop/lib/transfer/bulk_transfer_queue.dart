import 'dart:async';

import 'package:flutter/foundation.dart';

import '../lan/native_collaboration.dart';

typedef TransferTarget = ({int viewer, String label});
typedef TransferRequest = Future<Map<String, Object?>> Function(
  int viewer,
  Map<String, Object?> request,
);

final class BulkTransfer {
  BulkTransfer(this.target, this.path);

  final TransferTarget target;
  final String path;
  String get name => path.split(RegExp(r'[/\\]')).last;
  String phase = 'queued';
  String? error;
  int bytes = 0, size = 0;
  int? remoteTask;
  bool canceling = false;
  bool get terminal => switch (phase) {
    'complete' || 'failed' || 'canceled' => true,
    _ => false,
  };
}

final class BulkTransferQueue extends ChangeNotifier {
  BulkTransferQueue(NativeCollaboration? backend)
    : _request = backend?.request,
      _inspect = backend?.inspect;

  @visibleForTesting
  BulkTransferQueue.withTransport(this._request, this._inspect);

  static const maxFiles = 32;
  static const maxJobs = 128;
  static const parallelSends = 3;
  final TransferRequest? _request;
  final Map<String, Object?> Function(int viewer)? _inspect;
  final _jobs = <BulkTransfer>[];
  Timer? _timer;
  bool _disposed = false;

  Iterable<BulkTransfer> get jobs => _jobs;
  bool get available => _request != null;

  void enqueue(Iterable<String> paths, Iterable<TransferTarget> targets) {
    final files = paths.toSet();
    final peers = {for (final target in targets) target.viewer: target};
    if (files.isEmpty || peers.isEmpty || !available) return;
    if (files.length > maxFiles) throw const CollaborationIssue('limit');
    final added = [
      for (final target in peers.values)
        for (final file in files)
          if (!_jobs.any(
            (job) =>
                !job.terminal &&
                job.target.viewer == target.viewer &&
                job.path == file,
          ))
            BulkTransfer(target, file),
    ];
    if (_jobs.length + added.length > maxJobs) {
      throw const CollaborationIssue('limit');
    }
    _jobs.addAll(added);
    _advance();
  }

  void _advance() {
    if (_disposed) return;
    final busy = {
      for (final job in _jobs)
        if (!job.terminal && job.phase != 'queued') job.target.viewer,
    };
    for (final job in _jobs) {
      if (busy.length >= parallelSends) break;
      if (job.phase == 'queued' && busy.add(job.target.viewer)) {
        job.phase = 'starting';
        unawaited(_start(job));
      }
    }
    if (busy.isEmpty) {
      _timer?.cancel();
      _timer = null;
    } else {
      _timer ??= Timer.periodic(const Duration(milliseconds: 300), (_) {
        for (final job in _jobs) {
          if (!job.terminal && job.remoteTask != null) _poll(job);
        }
        _advance();
      });
    }
    notifyListeners();
  }

  Future<void> _start(BulkTransfer job) async {
    try {
      final response = await _request!(job.target.viewer, {
        'operation': 'upload_path',
        'path': job.path,
      });
      if (_disposed) return;
      final ok = response['ok'];
      if (ok is! Map || ok['task'] is! int) {
        throw const CollaborationIssue('invalid');
      }
      job.remoteTask = ok['task'] as int;
      job.phase = 'scanning';
      if (job.canceling) unawaited(_cancelRemote(job));
    } on CollaborationIssue catch (error) {
      job.phase = job.canceling ? 'canceled' : 'failed';
      job.error = error.code;
    }
    _advance();
  }

  void _poll(BulkTransfer job) {
    final info = _inspect!(job.target.viewer);
    final tasks = (info['tasks'] as List?)?.whereType<Map>();
    final task = tasks
        ?.where((task) => task['id'] == job.remoteTask)
        .firstOrNull;
    if (task == null) {
      job.phase = 'failed';
      job.error = 'disconnected';
      return;
    }
    final phase = task['phase'] as String? ?? 'failed';
    job.phase = phase == 'queued' ? 'scanning' : phase;
    job.error = task['error'] as String?;
    job.bytes = task['bytes'] as int? ?? 0;
    job.size = task['size'] as int? ?? 0;
  }

  void cancel(BulkTransfer job) {
    if (job.terminal || job.canceling) return;
    if (job.phase == 'queued') {
      job.phase = 'canceled';
    } else {
      job.canceling = true;
      if (job.remoteTask != null) unawaited(_cancelRemote(job));
    }
    _advance();
  }

  Future<void> _cancelRemote(BulkTransfer job) async {
    try {
      await _request!(job.target.viewer, {
        'operation': 'task',
        'task': job.remoteTask,
        'control': 'cancel',
      });
    } on CollaborationIssue catch (error) {
      if (_disposed || job.terminal) return;
      job.canceling = false;
      job.error = error.code;
      notifyListeners();
    }
  }

  void retry(BulkTransfer job) {
    if (!job.terminal || job.phase == 'complete') return;
    job
      ..phase = 'queued'
      ..remoteTask = null
      ..canceling = false
      ..error = null
      ..bytes = 0
      ..size = 0;
    _advance();
  }

  void clearFinished() {
    _jobs.removeWhere((job) => job.terminal);
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
