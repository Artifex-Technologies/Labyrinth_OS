# The test tone through the desktop's sound server; the host listens to what the sound card gets.
echo "$TONE" | base64 -d >/run/daily-check-tone.wav
chmod 644 /run/daily-check-tone.wav
u=$(id -u test)
runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" timeout 30 pw-play --volume 1.0 /run/daily-check-tone.wav
rc=$?
rm -f /run/daily-check-tone.wav
exit $rc
