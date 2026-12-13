import { Menu, MenuItem, MenuList, MenuPopover, MenuTrigger } from "@fluentui/react-components";
import { ArrowRotateClockwise20Regular, ArrowRotateCounterclockwise20Regular, Delete20Regular } from "@fluentui/react-icons";
import { useEffect, useRef } from "react";
import { controller, deletePage, rotatePage } from "../actions";
import { renderPage } from "../pdf/render";
import { useStore } from "../store";

// Thumbnails render one at a time so they never compete with the main view.
let queue: Promise<unknown> = Promise.resolve();
const enqueue = (job: () => Promise<unknown>) => (queue = queue.then(job, job));

const THUMB_WIDTH = 120;

function Thumb({ index, active, version }: { index: number; active: boolean; version: number }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    const button = buttonRef.current;
    if (!canvas || !button) return;
    let cancelled = false;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        observer.disconnect();
        enqueue(async () => {
          const doc = controller.document;
          if (cancelled || !doc || index >= doc.numPages) return;
          const { aspect } = await renderPage(doc, index + 1, THUMB_WIDTH, canvas);
          canvas.style.aspectRatio = String(aspect);
          canvas.classList.add("ready");
        });
      },
      { rootMargin: "300px 0px" },
    );
    observer.observe(button);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
  }, [index, version]);

  useEffect(() => {
    if (active) buttonRef.current?.scrollIntoView({ block: "nearest" });
  }, [active]);

  return (
    <Menu openOnContext positioning="after-top">
      <MenuTrigger disableButtonEnhancement>
        <button ref={buttonRef} className={`thumb${active ? " active" : ""}`} onClick={() => controller.goToPage(index + 1)} aria-label={`Page ${index + 1}`} aria-current={active ? "page" : undefined}>
          <canvas ref={canvasRef} />
          <span className="thumb-number">{index + 1}</span>
        </button>
      </MenuTrigger>
      <MenuPopover>
        <MenuList>
          <MenuItem icon={<ArrowRotateCounterclockwise20Regular />} onClick={() => void rotatePage(index, -90)}>
            Rotate page left
          </MenuItem>
          <MenuItem icon={<ArrowRotateClockwise20Regular />} onClick={() => void rotatePage(index, 90)}>
            Rotate page right
          </MenuItem>
          <MenuItem icon={<Delete20Regular />} onClick={() => void deletePage(index)}>
            Delete page
          </MenuItem>
        </MenuList>
      </MenuPopover>
    </Menu>
  );
}

export function Thumbnails() {
  const pageCount = useStore((s) => s.pageCount);
  const currentPage = useStore((s) => s.currentPage);
  const version = useStore((s) => s.docVersion);
  return (
    <nav className="thumbs" aria-label="Pages">
      {Array.from({ length: pageCount }, (_, i) => (
        <Thumb key={`${version}-${i}`} index={i} active={currentPage === i + 1} version={version} />
      ))}
    </nav>
  );
}
