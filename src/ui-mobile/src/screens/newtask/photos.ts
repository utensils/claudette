import { PHOTO_LIMITS } from "../../client";

export interface Photo {
  id: string;
  name: string;
  size: number;
  /** Base64 image bytes, as `send_chat_photos` takes them. */
  data: string;
}

const TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

export type PhotoProblem =
  | { kind: "type"; name: string }
  | { kind: "too_large"; name: string }
  | { kind: "too_many" }
  | { kind: "total" };

/** Which of `incoming` the host would take on top of `kept`, and why it would refuse the rest. */
export function admit(kept: readonly Photo[], incoming: readonly File[]): { accepted: File[]; problems: PhotoProblem[] } {
  const accepted: File[] = [];
  const problems: PhotoProblem[] = [];
  let total = kept.reduce((sum, p) => sum + p.size, 0);
  for (const f of incoming) {
    if (!TYPES.includes(f.type)) problems.push({ kind: "type", name: f.name });
    else if (f.size > PHOTO_LIMITS.maxBytesPerPhoto) problems.push({ kind: "too_large", name: f.name });
    else if (kept.length + accepted.length >= PHOTO_LIMITS.maxPhotos) problems.push({ kind: "too_many" });
    else if (total + f.size > PHOTO_LIMITS.maxTotalBytes) problems.push({ kind: "total" });
    else {
      accepted.push(f);
      total += f.size;
    }
  }
  return { accepted, problems };
}

/** The file's bytes as base64 (the data URL without its prefix). */
export function readBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error("read failed"));
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(",") + 1));
    };
    reader.readAsDataURL(file);
  });
}

/** A host-valid workspace name: ASCII letters, digits and inner hyphens only. */
export function slugFrom(description: string): string {
  const slug = description
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+/, "")
    .slice(0, 40)
    .replace(/-+$/, "");
  return slug || "new-task";
}

/** A chat title from the description: its first words, short enough for a branch name. */
export function titleFrom(description: string): string {
  const words = description.trim().split(/\s+/).slice(0, 6).join(" ");
  return words.length > 40 ? `${words.slice(0, 40).trimEnd()}` : words;
}

/** Megabytes (1024 x 1024 bytes) with up to two decimals, so 3,932,160 bytes reads as 3.75. */
export function megabytes(bytes: number): string {
  return String(Math.round((bytes / (1024 * 1024)) * 100) / 100);
}

/** Under a megabyte a size is shown in kilobytes (never "0 MB"). */
export const isSmall = (bytes: number): boolean => bytes < 1024 * 1024;

/** Kilobytes, at least 1. */
export function kilobytes(bytes: number): string {
  return String(Math.max(1, Math.round(bytes / 1024)));
}
