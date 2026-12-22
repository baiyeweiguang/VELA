"""Isolated encoder worker embedded in the Rust executable. No project imports."""
import json
import shutil
import subprocess
import sys
from pathlib import Path


def encode(page, encoder, clip, limit):
    command = [encoder, "-nostdin", "-loglevel", "error", "-f", "image2pipe",
               "-vcodec", "png", "-framerate", str(clip["fps"]), "-i", "pipe:0"]
    if clip["audio_frames"]:
        command += ["-i", "audio.wav", "-c:a", "aac", "-b:a", "192k"]
    command += ["-c:v", "libx264", "-preset", "medium", "-crf", "15",
                "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2,scale=out_color_matrix=bt709,format=yuv420p",
                "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
                "-movflags", "+faststart", "-fs", str(limit + 1), "movie.mp4"]
    with subprocess.Popen(command, stdin=subprocess.PIPE) as process:
        for i in range(clip["video_frames"]):
            page.evaluate("""t => {
                document.documentElement.setCurrentTime(t);
                for (const animation of document.getAnimations()) {
                    animation.pause();
                    animation.currentTime = t * 1000;
                }
            }""", clip["start"] + i / clip["fps"])
            process.stdin.write(page.screenshot(type="png"))
        process.stdin.close()
        if process.wait():
            raise RuntimeError("FFmpeg could not encode H.264/AAC")


def main():
    try:
        from playwright.sync_api import sync_playwright
        encoder = shutil.which("ffmpeg")
        if not encoder:
            import imageio_ffmpeg
            encoder = imageio_ffmpeg.get_ffmpeg_exe()
    except ImportError as error:
        raise RuntimeError("Install vela-svg[video] and run python -m playwright install chromium") from error
    clip = json.loads(sys.argv[1])
    # Intercept the top-level request too. The document gets no filesystem access.
    url = "https://vela.invalid/scene.svg"
    policy = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:"
    with sync_playwright() as api:
        browser = api.chromium.launch(executable_path=shutil.which("chromium"))
        page = browser.new_page(viewport={"width": clip["width"], "height": clip["height"]},
                                java_script_enabled=False, service_workers="block")
        page.route("**/*", lambda route: route.fulfill(
            content_type="image/svg+xml", body=Path("scene.svg").read_bytes(),
            headers={"Content-Security-Policy": policy}
        ) if route.request.url == url and route.request.is_navigation_request() else route.abort())
        page.goto(url)
        page.evaluate("""async () => {
            const svg = document.documentElement;
            svg.pauseAnimations();
            svg.style.width = '100vw';
            svg.style.height = '100vh';
            for (const animation of document.getAnimations()) animation.pause();
            await document.fonts.ready;
        }""")
        encode(page, encoder, clip, int(sys.argv[2]))
        browser.close()


try:
    main()
except Exception as error:
    sys.exit(str(error))
