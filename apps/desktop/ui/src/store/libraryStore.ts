import { create } from "zustand";
import type {
  FavFolder,
  FolderTrackItem,
  LocalPlaylist,
  LocalPlaylistTrackView,
  PlayHistoryEntry,
  SmartPlaylist,
  Track,
} from "../lib/ipc";

export type LibraryViewMode = "folder" | "playlist" | "smart" | "history" | "search";

interface LibraryStoreState {
  folders: FavFolder[];
  playlists: LocalPlaylist[];
  smartPlaylists: SmartPlaylist[];
  history: PlayHistoryEntry[];
  selectedFolderId: number | null;
  selectedPlaylistId: string | null;
  selectedSmartPlaylistId: string | null;
  folderTracks: FolderTrackItem[];
  playlistTracks: LocalPlaylistTrackView[];
  smartPlaylistTracks: LocalPlaylistTrackView[];
  searchResults: Track[];
  searchQuery: string;
  searchPage: number;
  searchTotal: number;
  searchHasMore: boolean;
  searchWarning: string | null;
  syncing: boolean;
  viewMode: LibraryViewMode;
  setFolders: (folders: FavFolder[]) => void;
  setPlaylists: (playlists: LocalPlaylist[]) => void;
  setSmartPlaylists: (smartPlaylists: SmartPlaylist[]) => void;
  setHistory: (history: PlayHistoryEntry[]) => void;
  setSelectedFolderId: (id: number | null) => void;
  setSelectedPlaylistId: (id: string | null) => void;
  setSelectedSmartPlaylistId: (id: string | null) => void;
  setFolderTracks: (tracks: FolderTrackItem[]) => void;
  setPlaylistTracks: (tracks: LocalPlaylistTrackView[]) => void;
  setSmartPlaylistTracks: (tracks: LocalPlaylistTrackView[]) => void;
  setSearchResults: (
    results: Track[],
    query?: string,
    meta?: { page?: number; total?: number; hasMore?: boolean; warning?: string | null },
  ) => void;
  setSyncing: (syncing: boolean) => void;
  setViewMode: (mode: LibraryViewMode) => void;
}

export const useLibraryStore = create<LibraryStoreState>((set) => ({
  folders: [],
  playlists: [],
  smartPlaylists: [],
  history: [],
  selectedFolderId: null,
  selectedPlaylistId: null,
  selectedSmartPlaylistId: null,
  folderTracks: [],
  playlistTracks: [],
  smartPlaylistTracks: [],
  searchResults: [],
  searchQuery: "",
  searchPage: 1,
  searchTotal: 0,
  searchHasMore: false,
  searchWarning: null,
  syncing: false,
  viewMode: "folder",
  setFolders: (folders) => set({ folders }),
  setPlaylists: (playlists) => set({ playlists }),
  setSmartPlaylists: (smartPlaylists) => set({ smartPlaylists }),
  setHistory: (history) => set({ history }),
  setSelectedFolderId: (selectedFolderId) => set({ selectedFolderId, viewMode: "folder" }),
  setSelectedPlaylistId: (selectedPlaylistId) =>
    set({ selectedPlaylistId, selectedSmartPlaylistId: null, viewMode: "playlist" }),
  setSelectedSmartPlaylistId: (selectedSmartPlaylistId) =>
    set({ selectedSmartPlaylistId, viewMode: "smart" }),
  setFolderTracks: (folderTracks) => set({ folderTracks }),
  setPlaylistTracks: (playlistTracks) => set({ playlistTracks }),
  setSmartPlaylistTracks: (smartPlaylistTracks) => set({ smartPlaylistTracks }),
  setSearchResults: (searchResults, searchQuery = "", meta) =>
    set({
      searchResults,
      searchQuery,
      searchPage: meta?.page ?? 1,
      searchTotal: meta?.total ?? searchResults.length,
      searchHasMore: meta?.hasMore ?? false,
      searchWarning: meta?.warning ?? null,
      viewMode: "search",
    }),
  setSyncing: (syncing) => set({ syncing }),
  setViewMode: (viewMode) => set({ viewMode }),
}));
