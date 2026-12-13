// Promise-based dialogs and toasts that non-React code (actions, the pdf
// controller) can call; React components render whatever is pending here.
import { create } from "zustand";

export type UnsavedChoice = "save" | "discard" | "cancel";
/** Where added pages go; `after` is a page number counted from 1. */
export type PagePosition = "start" | "end" | { after: number };
/** What the Add pages pop-up can answer: where the file's pages go, or one blank page at the end. */
export type AddPagesChoice = PagePosition | "blank";
export type ToastIntent = "success" | "error" | "info";

interface Pending<T> {
  resolve: (value: T) => void;
}

interface BridgeState {
  password: (Pending<string | null> & { retry: boolean }) | null;
  unsaved: (Pending<UnsavedChoice> & { name: string }) | null;
  signature: Pending<{ src: string; aspect: number } | null> | null;
  pagePosition: (Pending<AddPagesChoice | null> & { files: string[] }) | null;
  settings: boolean;
  organize: boolean;
  toast: ((intent: ToastIntent, message: string) => void) | null;
}

export const useBridge = create<BridgeState>()(() => ({
  password: null,
  unsaved: null,
  signature: null,
  pagePosition: null,
  settings: false,
  organize: false,
  toast: null,
}));

export function askPassword(retry: boolean): Promise<string | null> {
  return new Promise((resolve) => useBridge.setState({ password: { retry, resolve } }));
}

export function askUnsaved(name: string): Promise<UnsavedChoice> {
  return new Promise((resolve) => useBridge.setState({ unsaved: { name, resolve } }));
}

export function askSignature(): Promise<{ src: string; aspect: number } | null> {
  return new Promise((resolve) => useBridge.setState({ signature: { resolve } }));
}

/**
 * Asks where added pages go. With no file names (the toolbar's Add pages, before
 * any file is picked) it also offers a blank page at the end.
 */
export function askPagePosition(files: string[]): Promise<AddPagesChoice | null> {
  return new Promise((resolve) => useBridge.setState({ pagePosition: { files, resolve } }));
}

/** Opens the Organize pop-up: add pages, remove pages or split the document. */
export function openOrganize(): void {
  useBridge.setState({ organize: true });
}

export function openSettings(): void {
  useBridge.setState({ settings: true });
}

export const notify = {
  success: (message: string) => useBridge.getState().toast?.("success", message),
  error: (message: string) => useBridge.getState().toast?.("error", message),
  info: (message: string) => useBridge.getState().toast?.("info", message),
};
