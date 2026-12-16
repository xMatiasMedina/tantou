// The assistant's chats on disk, one record per window session ("Continue" on
// the home screen brings a session back). IndexedDB rather than localStorage:
// what the assistant read from a PDF can be large.
import type { AiMessage } from "../backend";
import type { ChatEntry } from "./assistant";

export interface SavedChat {
  id: string;
  title: string;
  renamed: boolean;
  updated: number;
  entries: ChatEntry[];
  history: AiMessage[];
}

export interface SavedChats {
  session: string;
  updated: number;
  /** Whether the assistant was showing. */
  open: boolean;
  activeId: string;
  chats: SavedChat[];
}

const STORE = "sessions";
/** Sessions kept: more than one, because several windows can be open at once. */
const KEEP = 20;

let opening: Promise<IDBDatabase> | null = null;

function database(): Promise<IDBDatabase> {
  opening ??= new Promise((resolve, reject) => {
    const request = indexedDB.open("tantou-chats", 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE, { keyPath: "session" }).createIndex("updated", "updated");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => {
      opening = null;
      reject(request.error ?? new Error("The chats couldn't be opened."));
    };
  });
  return opening;
}

export async function loadChats(session: string): Promise<SavedChats | null> {
  const db = await database();
  return new Promise((resolve, reject) => {
    const request = db.transaction(STORE).objectStore(STORE).get(session);
    request.onsuccess = () => resolve((request.result as SavedChats | undefined) ?? null);
    request.onerror = () => reject(request.error);
  });
}

/** Writes a session's chats (or removes the record when there are none) and drops the oldest sessions. */
export async function saveChats(record: SavedChats): Promise<void> {
  const db = await database();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite", { durability: "strict" });
    const store = tx.objectStore(STORE);
    if (record.chats.length) store.put(record);
    else store.delete(record.session);
    const keys = store.index("updated").getAllKeys();
    keys.onsuccess = () => keys.result.slice(0, Math.max(0, keys.result.length - KEEP)).forEach((key) => store.delete(key));
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error);
  });
}
