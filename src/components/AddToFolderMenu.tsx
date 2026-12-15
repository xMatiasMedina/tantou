import { Menu, MenuItem, MenuList, MenuPopover, MenuTrigger } from "@fluentui/react-components";
import { Checkmark20Regular, Folder20Regular, FolderAdd20Regular } from "@fluentui/react-icons";
import { folderOf, useFolders } from "../hubFolders";

/** "Add to folder" with the home screen's folders as a submenu, ticking the one the PDF is in. */
export function AddToFolderMenu({ path }: { path: string }) {
  const folders = useFolders((s) => s.folders);
  const move = useFolders((s) => s.move);
  const current = folderOf(folders, path)?.id;
  return (
    <Menu>
      <MenuTrigger disableButtonEnhancement>
        <MenuItem icon={<FolderAdd20Regular />}>Add to folder</MenuItem>
      </MenuTrigger>
      <MenuPopover>
        <MenuList>
          {folders.length === 0 && <MenuItem disabled>No folders yet: make one on the home screen</MenuItem>}
          {folders.map((f) => (
            <MenuItem key={f.id} icon={f.id === current ? <Checkmark20Regular /> : <Folder20Regular />} disabled={f.id === current} onClick={() => move([path], f.id)}>
              {f.name}
            </MenuItem>
          ))}
        </MenuList>
      </MenuPopover>
    </Menu>
  );
}
