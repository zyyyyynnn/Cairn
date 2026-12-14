import type { ResultIcon } from "cairn-native";
import {
  Folder, Cpu, FileCog, AppWindow, FileBox, FileText,
  Presentation, FileSpreadsheet, FileCode, FileBraces, FileTerminal, FileArchive,
  Disc, FileImage, Palette, FileVideoCamera, FileMusic, FileType,
  Database, FileSymlink, Logs, File,
} from "nsh-icon-lucide";

export const resultIcons: Record<ResultIcon, string> = {
  folder: Folder,
  cpu: Cpu,
  fileCog: FileCog,
  appWindow: AppWindow,
  fileBox: FileBox,
  fileText: FileText,
  presentation: Presentation,
  fileSpreadsheet: FileSpreadsheet,
  fileCode: FileCode,
  fileBraces: FileBraces,
  fileTerminal: FileTerminal,
  fileArchive: FileArchive,
  disc: Disc,
  fileImage: FileImage,
  palette: Palette,
  fileVideoCamera: FileVideoCamera,
  fileMusic: FileMusic,
  fileType: FileType,
  database: Database,
  fileSymlink: FileSymlink,
  logs: Logs,
  file: File,
};
