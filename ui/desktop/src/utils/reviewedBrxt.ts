import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';

interface Preview<Daemon> {
  daemon: Daemon;
  file: string;
  digest: string;
  manifest: unknown;
}

/** A workstation file may leave this machine only for the daemon and bytes shown in this window. */
export class ReviewedBrxt<Window extends object, Daemon extends object> {
  private readonly byWindow = new WeakMap<Window, Preview<Daemon>>();

  remember(window: Window, daemon: Daemon, file: string, bytes: Buffer, manifest: unknown): void {
    this.byWindow.set(window, {
      daemon,
      file,
      digest: createHash('sha256').update(bytes).digest('hex'),
      manifest,
    });
  }

  verify(window: Window, daemon: Daemon, file: string, bytes: Buffer, manifest: unknown): string {
    const preview = this.byWindow.get(window);
    if (
      !preview ||
      preview.daemon !== daemon ||
      preview.file !== file ||
      preview.digest !== createHash('sha256').update(bytes).digest('hex') ||
      !isDeepStrictEqual(preview.manifest, manifest)
    ) {
      throw new Error('The selected package or service changed. Review the package again.');
    }
    return preview.digest;
  }
}
