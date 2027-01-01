set -x
adb shell wm size
A=io.github.stalingino.cuelock
tap(){ for i in 1 2 3 4 5 6; do adb shell uiautomator dump /sdcard/u.xml >/dev/null 2>&1; adb pull -q /sdcard/u.xml u.xml >/dev/null; XY=$(python3 - "$1" <<'P'
import re,sys
for n in re.findall(r'<node [^>]*>',open('u.xml').read()):
    if 'text="%s"'%sys.argv[1] in n:
        a=list(map(int,re.search(r'bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"',n).groups())); print((a[0]+a[2])//2,(a[1]+a[3])//2); break
P
); [ -n "$XY" ] && adb shell input tap $XY && return; sleep 2; done; echo "NOT FOUND $1"; }
shot(){ adb exec-out screencap -p > shots/$1.png; }
mkdir -p shots
adb install -r android/app/build/outputs/apk/debug/app-debug.apk; adb install -r android/player/build/outputs/apk/debug/player-debug.apk
adb shell pm grant $A android.permission.RECORD_AUDIO; adb shell pm grant $A android.permission.POST_NOTIFICATIONS
adb shell appops set $A SYSTEM_ALERT_WINDOW allow; adb shell appops set $A PROJECT_MEDIA allow
adb logcat -c; (adb logcat -v time > shots/log.txt &)
adb shell am start -n $A/.MainActivity; sleep 6; shot 1-setup
adb shell input tap 540 400; sleep 2; adb shell input text 'bleach%ss01e119'; sleep 9; shot 1b-typed; adb shell input keyevent 111; sleep 2; tap Start; sleep 4; shot 2-start; tap Download; sleep 2; shot 2b
for i in $(seq 100); do grep -q "No sound" shots/log.txt && break; sleep 5; done; shot 3-nothing-playing
adb shell am start -n test.player/.Main --ez block true; sleep 25; shot 4-blocked-over
adb shell am start -n $A/.MainActivity; sleep 3; shot 5-blocked
tap "Use the microphone"; sleep 5; shot 5b-switched; sleep 20; shot 6-microphone; adb shell dumpsys activity services $A | grep -i "foreground\|type" | head
tap Stop; sleep 3; adb shell input swipe 160 500 160 100; sleep 1; adb shell input swipe 160 500 160 100; sleep 1; tap "This phone’s audio"; shot 7-stopped
adb shell media volume --stream 3 --set 0; adb shell am start -n $A/.MainActivity; sleep 2; tap Start; sleep 14
adb shell am start -n test.player/.Main --ez block true; sleep 30; adb shell am start -n $A/.MainActivity; sleep 2; shot 8-blocked-volume-zero
adb shell am start -n test.player/.Main --ez block false; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do sleep 4; shot 9-allowed-$i; done
adb shell am start -n $A/.MainActivity; sleep 2; shot 10-allowed
grep -i "cuelock\|FATAL\|AndroidRuntime" shots/log.txt | grep -v "ActivityTaskManager\|PackageManager" | tail -40
