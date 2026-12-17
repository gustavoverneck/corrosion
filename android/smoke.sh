#!/usr/bin/env bash
# Teste de fumaça no emulador: instala o APK, abre o app, liga o áudio e
# registra tela + logcat. As telas vão para o log em base64 (entre marcadores).
set -u
pkg=io.github.gustavoverneck.corrosion
apk=$(ls apk/*.apk | head -1)
mkdir -p out
adb install -r -g "$apk" || exit 1
adb shell pm grant $pkg android.permission.RECORD_AUDIO || true
adb logcat -c
adb shell am start -W -n $pkg/android.app.NativeActivity
shot() {
    adb exec-out screencap -p > "out/$1.png"
    echo "=====TELA $1 INICIO====="
    base64 -w 900 "out/$1.png"
    echo "=====TELA $1 FIM====="
}
sleep 25
adb logcat -d -s Corrosion:V | tail -20
shot abriu
if adb shell pidof $pkg >/dev/null; then echo "APP RODANDO"; else echo "APP FECHOU"; fi
# Toca em "Ligar" (canto superior esquerdo) e espera o áudio subir.
size=$(adb shell wm size | tail -1 | awk '{print $3}')
echo "tela: $size"
w=${size%x*}; h=${size#*x}
if [ "$w" -lt "$h" ]; then t=$w; w=$h; h=$t; fi
adb shell input tap $((w * 5 / 100)) $((h * 10 / 100))
sleep 8
shot ligado
if adb shell pidof $pkg >/dev/null; then echo "APP RODANDO"; else echo "APP FECHOU"; fi
# Abre as Configurações (canto superior direito) e a página de áudio.
adb shell input tap $((w * 94 / 100)) $((h * 4 / 100))
sleep 4
shot config
echo "=====LOGCAT====="
adb logcat -d | grep -iE "corrosion|aaudio|AudioStream|AudioFlinger|egui|winit|FATAL|panic|DEBUG  :|EGL|GLES|Surface" | grep -v "Access denied finding" | tail -250
