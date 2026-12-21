// Port of Swift `CAImport` (MessengerKit/Accounts/AccountForm.swift): copies a picked CA file into the data directory,
// where `AccountService` finds it by name.
import { Directory, File } from 'expo-file-system';

/** A picked file: its URI (`file://` or Android's `content://`) and, when the picker gave one, its display name. */
export interface PickedFile {
  uri: string;
  name?: string | null;
}

/** The last part of a path-like name (a picked name is never a path). */
const lastPart = (name: string): string => name.slice(name.lastIndexOf('/') + 1);

/**
 * Copies `source` into `directory` (a `file://` URI, made when missing) and returns the stored file name: the source's
 * own, or with " 2", " 3"… before the extension when that name is taken. An existing file is never overwritten.
 */
export async function importCA(source: PickedFile, directory: string): Promise<string> {
  const from = new File(source.uri);
  const original = lastPart(source.name?.trim() || from.name);
  const target = new Directory(directory);
  if (!target.exists) target.create({ intermediates: true, idempotent: true });
  const dot = original.lastIndexOf('.');
  const hasExtension = dot > 0;
  const base = hasExtension ? original.slice(0, dot) : original;
  const extension = hasExtension ? original.slice(dot + 1) : '';
  let name = original;
  for (let n = 2; new File(target, name).exists; n++) {
    name = hasExtension ? `${base} ${n}.${extension}` : `${base} ${n}`;
  }
  await from.copy(new File(target, name));
  return name;
}

/** The data directory's CA files, by name: what `AccountService` reads (`path`) and deletes (`remove`). */
export class CADirectory {
  /** `uri`: a `file://` URI of the directory (made at the first import). */
  constructor(readonly uri: string) {}

  /** The file-system path of the stored file `name`: what `Account.caFile` carries to the native side. */
  path(name: string): string {
    const directory = this.uri.startsWith('file://') ? decodeURI(this.uri.slice('file://'.length)) : this.uri;
    return `${directory.replace(/\/+$/, '')}/${name}`;
  }

  /** Deletes the stored file `name`; a missing one is not an error. */
  async remove(name: string): Promise<void> {
    const file = new File(new Directory(this.uri), name);
    if (file.exists) file.delete();
  }

  /** `importCA` into this directory. */
  import(source: PickedFile): Promise<string> {
    return importCA(source, this.uri);
  }
}
