import 'dart:convert';
import 'dart:ffi' as ffi;

import 'package:ffi/ffi.dart';

typedef NativePost =
    ffi.NativeFunction<ffi.Bool Function(ffi.Int64, ffi.Pointer<ffi.Void>)>;
typedef JsonOpen = ffi.Pointer<ffi.Void> Function(int);
typedef JsonExchange = ffi.Pointer<ffi.Void> Function(
  ffi.Pointer<ffi.Uint8>,
  int,
);

class NativeJson {
  NativeJson._(this.library)
    : _read = library
          .lookupFunction<
            ffi.Size Function(
              ffi.Pointer<ffi.Void>,
              ffi.Pointer<ffi.Uint8>,
              ffi.Size,
            ),
            int Function(ffi.Pointer<ffi.Void>, ffi.Pointer<ffi.Uint8>, int)
          >('nexdesk_json_read'),
      _release = library
          .lookupFunction<
            ffi.Void Function(ffi.Pointer<ffi.Void>),
            void Function(ffi.Pointer<ffi.Void>)
          >('nexdesk_json_release');

  static NativeJson? tryLoad(ffi.DynamicLibrary library) =>
      library.providesSymbol('nexdesk_json_read') &&
          library.providesSymbol('nexdesk_json_release')
      ? NativeJson._(library)
      : null;

  final ffi.DynamicLibrary library;
  final int Function(ffi.Pointer<ffi.Void>, ffi.Pointer<ffi.Uint8>, int) _read;
  final void Function(ffi.Pointer<ffi.Void>) _release;

  JsonOpen? open(String symbol) => library.providesSymbol(symbol)
      ? library.lookupFunction<
          ffi.Pointer<ffi.Void> Function(ffi.Uint64),
          JsonOpen
        >(symbol)
      : null;

  JsonExchange? exchange(String symbol) => library.providesSymbol(symbol)
      ? library.lookupFunction<
          ffi.Pointer<ffi.Void> Function(ffi.Pointer<ffi.Uint8>, ffi.Size),
          JsonExchange
        >(symbol)
      : null;

  Map<String, Object?>? read(ffi.Pointer<ffi.Void> snapshot) {
    if (snapshot == ffi.nullptr) return null;
    try {
      final length = _read(snapshot, ffi.nullptr, 0);
      if (length <= 0 || length > 1024 * 1024) {
        throw const FormatException('Invalid native JSON length');
      }
      return using((arena) {
        final output = arena<ffi.Uint8>(length);
        if (_read(snapshot, output, length) != length) {
          throw const FormatException('Invalid native JSON result');
        }
        return decodeNativeJson(output, length);
      });
    } finally {
      _release(snapshot);
    }
  }
}

Map<String, Object?> decodeNativeJson(ffi.Pointer<ffi.Uint8> bytes, int size) =>
    (jsonDecode(utf8.decode(bytes.asTypedList(size))) as Map)
        .cast<String, Object?>();
