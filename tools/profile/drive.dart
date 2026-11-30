import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:nexdesk_desktop/connection/desktop_settings.dart';
import 'package:nexdesk_desktop/connection/video_quality.dart';
import 'package:nexdesk_desktop/lan/native_desktop.dart';
import 'package:nexdesk_desktop/lan/session_window.dart';

void driveProfile(NativeDesktop? native, List<String> args) {
  final directory = Platform.environment['NEXDESK_BENCH_DIR'];
  if (directory == null || native == null) return;
  final decodeOnly = Platform.environment['NEXDESK_BENCH_DECODE_ONLY'] == '1';
  final single = int.tryParse(Platform.environment['NEXDESK_BENCH_SINGLE'] ?? '');
  File file(String name) => File('$directory/$name');
  if (args.length == 2 && args.first == SessionWindowLaunch.argument) {
    final id = SessionWindowLaunch.decode(args.last).viewer;
    Timer.periodic(const Duration(milliseconds: 400), (clock) async {
      if (!file('close-$id').existsSync()) return;
      clock.cancel();
      await native.preview.stop(id);
      await SessionWindow.close();
    });
    return;
  }
  WidgetsBinding.instance.addPostFrameCallback((_) async {
    final collaboration = native.collaboration!;
    int now() => DateTime.now().millisecondsSinceEpoch;
    void record(Map<String, Object?> item) => file('stages.jsonl').writeAsStringSync(
      '${jsonEncode({'at':now(), ...item})}\n', mode:FileMode.append);
    Future<void> waitFor(bool Function() ready, String label, {int seconds = 60}) async {
      final clock = Stopwatch()..start();
      while (!ready()) {
        if (clock.elapsed.inSeconds >= seconds) throw StateError(label);
        await Future<void>.delayed(const Duration(milliseconds: 100));
      }
    }
    Future<void> phase(String label, int seconds, [int? viewer]) async {
      record({'phase':label});
      final clock=Stopwatch()..start();
      while (clock.elapsed.inSeconds < seconds) {
        if (viewer != null) {
          final state=native.preview.inspect(viewer);
          final info=collaboration.inspect(viewer);
          final session=info['session'] as Map? ?? {};
          final media=session['media'] as Map? ?? {};
          if(state.status != 2) throw StateError('session ended in $label: ${state.status}');
          record({'observation':label, 'width':state.width,'height':state.height,'presented':state.presented,
            'frames':media['video_frames'],'bytes':media['video_bytes'],'decoder':media['codec_implementation'],
            'fps':session['frames_per_second'],'kbps':session['kilobits_per_second']});
        }
        await Future<void>.delayed(const Duration(seconds: 2));
      }
    }
    try {
      record({'phase':'first_paint'});
      await phase('idle',18);
      SessionWindow.onClosed((id)=>file('closed-$id').writeAsStringSync('yes'));
      for(final size in single!=null ? [single] : decodeOnly ? [1080,2160] : [1080,2160,1080]) {
        final credentials=jsonDecode(file('fixture.json').readAsStringSync()) as Map;
        final port=credentials['port'] as int;
        record({'phase':'connect-$size'});
        final id=native.connect('127.0.0.1',port,credentials['code'] as String,
          control:false, remember:false, stored:false, capabilities:0);
        if(id == 0) throw StateError('no viewer handle');
        var trusted=false;
        await waitFor((){
          final state=native.preview.inspect(id).status;
          if(state==12 && !trusted) {
            if(native.inspect(id).identity!=credentials['identity']) throw StateError('fixture identity changed');
            trusted=native.trust(id);
          }
          if(!{0,1,2,9,11,12}.contains(state)) throw StateError('connection status $state');
          return state==2;
        },'connection timed out');
        final quality=VideoQuality(profile:VideoProfile.clear,fps:30,
            resolution:StreamResolution.values.firstWhere((v)=> v.shortSide==size));
        final cfg=DesktopSettings(quality:'clear',fps:30,streamResolution:quality.resolution);
        final launch=SessionWindowLaunch(viewer:id,address:'127.0.0.1',port:port,origin:null,settings:cfg,saved:false);
        if(!decodeOnly && !await SessionWindow.open(launch,'NexDesk · resource test')) throw StateError('window open failed');
        await waitFor(()=>(collaboration.inspect(id)['session'] as Map?)?['capabilities'] is int,'no session channel');
        if(decodeOnly) await collaboration.setQuality(id,quality);
        await waitFor((){
          final state=native.preview.inspect(id);
          return state.height==size && (decodeOnly || state.presented>2);
        },'no $size visible video frames');
        file('motion').writeAsStringSync('static');
        await phase('static-$size',24,id);
        file('motion').writeAsStringSync('scroll');
        await phase('scroll-$size',26,id);
        file('motion').writeAsStringSync('static');
        if(single!=null) break;
        record({'phase':'disconnect-$size'});
        if(decodeOnly) {
          await native.preview.stop(id);
        } else {
          file('close-$id').writeAsStringSync('yes');
          await waitFor(()=>file('closed-$id').existsSync(),'window close timed out');
        }
        await phase('disconnected-$size',17);
      }
      record({'phase':'done'});
    } catch(e,st) {
      record({'failure':'$e','trace':'$st'});
    }
  });
}
