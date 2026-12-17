#!/usr/bin/env bash
# Empacota target/aarch64-linux-android/release/libcorrosion.so num APK assinado.
# Usa só as ferramentas do SDK (aapt2, zipalign, apksigner): sem Gradle.
#
# Variáveis:
#   ANDROID_HOME        SDK do Android (com build-tools e uma plataforma)
#   ANDROID_NDK_HOME    NDK (para copiar libc++_shared.so, se for preciso)
#   KEYSTORE            arquivo .jks/.p12 para assinar (opcional)
#   KEYSTORE_PASSWORD   senha da chave
#   OUT                 nome do APK (padrão: dist/corrosion-android.apk)
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
IFS=. read -r major minor patch <<<"$version"
code=$((major * 10000 + minor * 100 + patch))
out=${OUT:-dist/corrosion-android.apk}

bt=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
# A plataforma só serve para ligar os recursos: a estável mais nova (sem betas).
platform=$(ls -d "$ANDROID_HOME"/platforms/android-* | grep -E 'android-[0-9]+$' | sort -V | tail -1)
echo "build-tools: $bt"
echo "plataforma:  $platform"
echo "versão:      $version ($code)"

work=$(mktemp -d)
"$bt/aapt2" compile --dir android/res -o "$work/res.zip"
"$bt/aapt2" link -o "$work/base.apk" \
    -I "$platform/android.jar" \
    --manifest android/AndroidManifest.xml \
    --min-sdk-version 26 --target-sdk-version 34 \
    --version-code "$code" --version-name "$version" \
    "$work/res.zip"

mkdir -p "$work/lib/arm64-v8a"
so=target/aarch64-linux-android/release/libcorrosion.so
cp "$so" "$work/lib/arm64-v8a/"
# Se alguma dependência em C++ pedir a libc++ do NDK, ela vai junto.
readelf=$(ls "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/llvm-readelf 2>/dev/null | head -1 || true)
if [ -n "$readelf" ] && "$readelf" -d "$so" | grep -q 'libc++_shared.so'; then
    cp "$(ls "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so | head -1)" "$work/lib/arm64-v8a/"
    echo "incluída libc++_shared.so"
fi
[ -n "$readelf" ] && "$readelf" -d "$so" | grep NEEDED || true

(cd "$work" && zip -q -0 -r base.apk lib)
"$bt/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"

if [ -z "${KEYSTORE:-}" ]; then
    # Sem a chave oficial: assina com uma chave de teste descartável.
    KEYSTORE="$work/teste.jks"
    KEYSTORE_PASSWORD=teste123
    keytool -genkeypair -keystore "$KEYSTORE" -storepass "$KEYSTORE_PASSWORD" -keypass "$KEYSTORE_PASSWORD" \
        -alias corrosion -keyalg RSA -keysize 2048 -validity 30 -dname "CN=Corrosion teste" >/dev/null 2>&1
    echo "ATENÇÃO: assinado com chave de teste"
fi
mkdir -p "$(dirname "$out")"
KS_PASS="$KEYSTORE_PASSWORD" "$bt/apksigner" sign \
    --ks "$KEYSTORE" --ks-key-alias corrosion --ks-pass env:KS_PASS --key-pass env:KS_PASS \
    --out "$out" "$work/aligned.apk"
"$bt/apksigner" verify --print-certs "$out" | head -3
ls -la "$out"
rm -rf "$work"
