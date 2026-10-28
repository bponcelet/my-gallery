// Background thumbnail generation in the webview, for media the Rust side
// cannot decode: video poster frames (and images the OS decoders missed but
// the webview can display). Results are stored by the backend.
import { api, fileSrc, type ThumbnailRequest } from "../api";
import { libraryPath, notifyLibraryChanged } from "../stores/library";

const BATCH_SIZE = 8;
const THUMB_EDGE = 512;
const LOAD_TIMEOUT_MS = 20000;

let running = false;
let rerun = false;

type Rendered = { bytes: Uint8Array; width: number; height: number; duration: number | null };

function withTimeout<T>(promise: Promise<T>, label: string): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = window.setTimeout(() => reject(new Error(`${label} timed out`)), LOAD_TIMEOUT_MS);
    promise.then(
      (value) => {
        window.clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        window.clearTimeout(timer);
        reject(error);
      }
    );
  });
}

function once(target: EventTarget, event: string): Promise<void> {
  return new Promise((resolve, reject) => {
    target.addEventListener(event, () => resolve(), { once: true });
    target.addEventListener("error", () => reject(new Error(`Cannot load media (${event})`)), {
      once: true,
    });
  });
}

async function encode(source: CanvasImageSource, width: number, height: number): Promise<Uint8Array> {
  const scale = Math.min(1, THUMB_EDGE / Math.max(width, height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("Canvas unavailable");
  }
  context.drawImage(source, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", 0.85));
  if (!blob) {
    throw new Error("Encoding failed");
  }
  return new Uint8Array(await blob.arrayBuffer());
}

async function renderVideo(src: string): Promise<Rendered> {
  const video = document.createElement("video");
  video.crossOrigin = "anonymous";
  video.muted = true;
  video.playsInline = true;
  video.preload = "auto";
  try {
    const loaded = once(video, "loadeddata");
    video.src = src;
    await withTimeout(loaded, "Video load");
    const duration = Number.isFinite(video.duration) ? video.duration : null;
    // A frame slightly into the clip avoids black lead-in frames.
    const seeked = once(video, "seeked");
    video.currentTime = Math.min(1, (duration ?? 0) * 0.1);
    await withTimeout(seeked, "Video seek");
    const bytes = await encode(video, video.videoWidth, video.videoHeight);
    return { bytes, width: video.videoWidth, height: video.videoHeight, duration };
  } finally {
    video.removeAttribute("src");
    video.load();
  }
}

async function renderImage(src: string): Promise<Rendered> {
  const image = new Image();
  image.crossOrigin = "anonymous";
  image.src = src;
  await withTimeout(image.decode(), "Image decode");
  const bytes = await encode(image, image.naturalWidth, image.naturalHeight);
  return { bytes, width: image.naturalWidth, height: image.naturalHeight, duration: null };
}

async function processOne(path: string, request: ThumbnailRequest): Promise<boolean> {
  try {
    const src = fileSrc(request.original_path);
    const rendered =
      request.media_type === "video" ? await renderVideo(src) : await renderImage(src);
    await api.saveGeneratedThumbnail(
      path,
      request.id,
      rendered.bytes,
      rendered.width || null,
      rendered.height || null,
      rendered.duration
    );
    return true;
  } catch (error) {
    console.warn(`[thumbnails] asset ${request.id}: ${error}`);
    await api.reportThumbnailFailure(path, request.id);
    return false;
  }
}

/** Generates missing thumbnails in batches; safe to call repeatedly. */
export async function processPendingThumbnails() {
  if (running) {
    rerun = true;
    return;
  }
  running = true;
  try {
    do {
      rerun = false;
      const path = libraryPath.value;
      if (!path) {
        return;
      }
      for (;;) {
        const batch = await api.pendingThumbnails(path, BATCH_SIZE);
        if (batch.length === 0) {
          break;
        }
        let saved = 0;
        for (const request of batch) {
          if (await processOne(path, request)) {
            saved += 1;
          }
        }
        if (saved > 0) {
          await notifyLibraryChanged();
        }
      }
    } while (rerun);
  } finally {
    running = false;
  }
}
