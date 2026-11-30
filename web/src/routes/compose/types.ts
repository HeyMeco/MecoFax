import type { DraftItem } from '../../lib/api/types';

/** A draft item with a stable client-side key (for keyed lists / drag & drop). */
export interface GridItem extends DraftItem {
  key: string;
}

export interface UploadTask {
  id: number;
  name: string;
  size: number;
  progress: number;
  status: 'queued' | 'uploading' | 'done' | 'error';
  error?: string;
  file: File;
}
