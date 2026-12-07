export const MAX_NOTE_IMAGE_BYTES = 5 * 1024 * 1024;

export const ALLOWED_RASTER_IMAGE_MIMES = new Set([
  'image/png',
  'image/jpeg',
  'image/webp',
  'image/gif',
]);

const SAFE_RASTER_DATA_URI_RE =
  /^data:image\/(?:png|jpe?g|webp|gif);base64,[A-Za-z0-9+/=\s]+$/i;

/**
 * Allows only inline base64 raster data URIs (`png`, `jpeg`, `webp`, `gif`),
 * explicitly blocking `data:image/svg+xml`, `javascript:`, and remote tracking pixels.
 */
export function isSafeRasterImageSrc(raw: string): boolean {
  return SAFE_RASTER_DATA_URI_RE.test(raw.trim());
}
