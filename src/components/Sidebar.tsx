import { useRef, useState } from "react";
import { formatViewers, useI18n } from "../i18n";
import { PanelLeft } from "lucide-react";
import { cn } from "../lib/utils";
import { useCollaborations } from "../hooks";
import { ChannelActionButtons } from "./ChannelActionButtons";
import type { UserInfo, TopStream, ActiveTab, Collaboration, CollaborationMap } from "../types";

interface SidebarProps {
  isOpen: boolean;
  setIsOpen: (open: boolean) => void;
  activeTab: ActiveTab;
  currentChannel: string | null;
  gridChannels: string[];
  canAddToGrid: boolean;
  onSelectChannel: (login: string) => void;
  onAddToGrid: (login: string) => void;
  onOpenPopout: (login: string) => void;
  // Following tab
  followedChannels: UserInfo[];
  isLoadingFollowed: boolean;
  isLoggedIn: boolean;
  // Browse tab
  topStreams: TopStream[];
  isLoadingBrowse: boolean;
}

export function Sidebar({
  isOpen,
  setIsOpen,
  activeTab,
  currentChannel,
  gridChannels,
  canAddToGrid,
  onSelectChannel,
  onAddToGrid,
  onOpenPopout,
  followedChannels,
  isLoadingFollowed,
  isLoggedIn,
  topStreams,
  isLoadingBrowse,
}: SidebarProps) {
  const { t } = useI18n();
  const channelIds =
    activeTab === "following" ? followedChannels.map((c) => c.id) : topStreams.map((s) => s.broadcaster.id);
  const collabs = useCollaborations(channelIds);

  return (
    <aside
      className={cn(
        "bg-surface transition-all duration-300 flex flex-col border-r border-border z-40",
        isOpen ? "w-60" : "w-12"
      )}
    >
      <div
        className={cn(
          "p-3 flex items-center",
          isOpen ? "justify-between" : "justify-center"
        )}
      >
        {isOpen && (
          <span className="font-bold text-[13px] uppercase tracking-wide text-muted">
            {activeTab === "following" ? t("sidebar.followed") : t("sidebar.topStreams")}
          </span>
        )}
        <button
          onClick={() => setIsOpen(!isOpen)}
          className="hover:bg-hover p-1 rounded-md transition-colors"
        >
          <PanelLeft className="w-4 h-4" />
        </button>
      </div>

      <div
        className={cn(
          "flex-1 overflow-y-auto overflow-x-hidden",
          isOpen ? "scrollbar-overlay" : "scrollbar-none"
        )}
      >
        {activeTab === "following" ? (
          <FollowingList
            channels={followedChannels}
            collabs={collabs}
            isLoading={isLoadingFollowed}
            isLoggedIn={isLoggedIn}
            isSidebarOpen={isOpen}
            currentChannel={currentChannel}
            gridChannels={gridChannels}
            canAddToGrid={canAddToGrid}
            onSelectChannel={onSelectChannel}
            onAddToGrid={onAddToGrid}
            onOpenPopout={onOpenPopout}
          />
        ) : (
          <TopStreamsList
            streams={topStreams}
            collabs={collabs}
            isLoading={isLoadingBrowse}
            isSidebarOpen={isOpen}
            currentChannel={currentChannel}
            gridChannels={gridChannels}
            canAddToGrid={canAddToGrid}
            onSelectChannel={onSelectChannel}
            onAddToGrid={onAddToGrid}
            onOpenPopout={onOpenPopout}
          />
        )}
      </div>
    </aside>
  );
}

interface FollowingListProps {
  channels: UserInfo[];
  collabs: CollaborationMap;
  isLoading: boolean;
  isLoggedIn: boolean;
  isSidebarOpen: boolean;
  currentChannel: string | null;
  gridChannels: string[];
  canAddToGrid: boolean;
  onSelectChannel: (login: string) => void;
  onAddToGrid: (login: string) => void;
  onOpenPopout: (login: string) => void;
}

function FollowingList({
  channels,
  collabs,
  isLoading,
  isLoggedIn,
  isSidebarOpen,
  currentChannel,
  gridChannels,
  canAddToGrid,
  onSelectChannel,
  onAddToGrid,
  onOpenPopout,
}: FollowingListProps) {
  const { t } = useI18n();
  if (isLoading) {
    return isSidebarOpen ? (
      <div className="p-4 text-center text-muted text-sm">{t("sidebar.loading")}</div>
    ) : null;
  }

  if (channels.length === 0) {
    return isSidebarOpen ? (
      <div className="p-4 text-center text-muted text-sm">
        {isLoggedIn ? t("sidebar.noLiveFollowed") : t("sidebar.loginForFollowed")}
      </div>
    ) : null;
  }

  return (
    <>
      {channels.map((c) => (
        <ChannelItem
          key={c.login}
          login={c.login}
          displayName={c.displayName}
          profileImageURL={c.profileImageURL}
          streamTitle={c.stream?.title}
          gameName={c.stream?.game?.name}
          viewersCount={c.stream?.viewersCount}
          collab={collabs[c.id]}
          isActive={currentChannel === c.login}
          isInGrid={gridChannels.includes(c.login)}
          canAddToGrid={canAddToGrid}
          isSidebarOpen={isSidebarOpen}
          onSelect={() => onSelectChannel(c.login)}
          onAddToGrid={() => onAddToGrid(c.login)}
          onOpenPopout={() => onOpenPopout(c.login)}
        />
      ))}
    </>
  );
}

interface TopStreamsListProps {
  streams: TopStream[];
  collabs: CollaborationMap;
  isLoading: boolean;
  isSidebarOpen: boolean;
  currentChannel: string | null;
  gridChannels: string[];
  canAddToGrid: boolean;
  onSelectChannel: (login: string) => void;
  onAddToGrid: (login: string) => void;
  onOpenPopout: (login: string) => void;
}

function TopStreamsList({
  streams,
  collabs,
  isLoading,
  isSidebarOpen,
  currentChannel,
  gridChannels,
  canAddToGrid,
  onSelectChannel,
  onAddToGrid,
  onOpenPopout,
}: TopStreamsListProps) {
  const { t } = useI18n();
  if (isLoading) {
    return isSidebarOpen ? (
      <div className="p-4 text-center text-muted text-sm">{t("sidebar.loadingTop")}</div>
    ) : null;
  }

  return (
    <>
      {streams.map((s) => (
        <ChannelItem
          key={s.id}
          login={s.broadcaster.login}
          displayName={s.broadcaster.displayName}
          profileImageURL={s.broadcaster.profileImageURL}
          streamTitle={s.title}
          gameName={s.game?.name}
          viewersCount={s.viewersCount}
          collab={collabs[s.broadcaster.id]}
          isActive={currentChannel === s.broadcaster.login}
          isInGrid={gridChannels.includes(s.broadcaster.login)}
          canAddToGrid={canAddToGrid}
          isSidebarOpen={isSidebarOpen}
          onSelect={() => onSelectChannel(s.broadcaster.login)}
          onAddToGrid={() => onAddToGrid(s.broadcaster.login)}
          onOpenPopout={() => onOpenPopout(s.broadcaster.login)}
        />
      ))}
    </>
  );
}

interface ChannelItemProps {
  login: string;
  displayName: string;
  profileImageURL: string;
  streamTitle?: string;
  gameName?: string;
  viewersCount?: number;
  collab?: Collaboration;
  isActive: boolean;
  isInGrid: boolean;
  canAddToGrid: boolean;
  isSidebarOpen: boolean;
  onSelect: () => void;
  onAddToGrid: () => void;
  onOpenPopout: () => void;
}

function ChannelItem({
  login,
  displayName,
  profileImageURL,
  streamTitle,
  gameName,
  viewersCount,
  collab,
  isActive,
  isInGrid,
  canAddToGrid,
  isSidebarOpen,
  onSelect,
  onAddToGrid,
  onOpenPopout,
}: ChannelItemProps) {
  const { t, language } = useI18n();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const guest = collab?.guests[0];
  const guestNames = collab?.guests.map((g) => g.displayName).join(", ");
  const [tooltipPos, setTooltipPos] = useState<{ top: number; left: number } | null>(null);

  const handleClick = (e: React.MouseEvent) => {
    if (e.shiftKey) {
      e.preventDefault();
      onAddToGrid();
    } else {
      onSelect();
    }
  };

  const handleMouseEnter = () => {
    if (!buttonRef.current) return;
    const r = buttonRef.current.getBoundingClientRect();
    setTooltipPos({ top: r.top + r.height / 2, left: r.right + 8 });
  };

  return (
    <div className={cn("group/row relative", isActive && "bg-elevated")}>
      <button
        ref={buttonRef}
        onClick={handleClick}
        onMouseEnter={handleMouseEnter}
        onMouseLeave={() => setTooltipPos(null)}
        className="group/item w-full flex items-center p-2 hover:bg-hover transition-colors"
        aria-label={streamTitle ? `${displayName} — ${streamTitle}` : displayName}
      >
        <div className="relative w-8 h-8 flex-shrink-0">
          <div className="w-full h-full bg-elevated rounded-full overflow-hidden border border-border">
            {profileImageURL ? (
              <img src={profileImageURL} alt={login} />
            ) : (
              <div className="w-full h-full bg-elevated" />
            )}
          </div>
          {guest && (
            // The ring takes the row colour, so it reads as a gap cut into the main avatar.
            <img
              src={guest.profileImageURL}
              alt=""
              className={cn(
                "absolute -right-px -bottom-px w-4 h-4 rounded-full bg-elevated ring-2 group-hover/item:ring-hover",
                isActive ? "ring-elevated" : "ring-surface"
              )}
            />
          )}
        </div>
        {isSidebarOpen && (
          <div className="ml-3 flex-1 min-w-0 flex flex-col items-start overflow-hidden text-left">
            <span className="select-text font-semibold text-[13px] truncate w-full">{displayName}</span>
            <span className="text-[11px] text-muted truncate w-full italic">
              {gameName || t("channel.streaming")}
            </span>
          </div>
        )}
        {isSidebarOpen && viewersCount !== undefined && (
          <div className="flex items-center gap-1 flex-shrink-0 ml-2">
            <div className="w-2 h-2 bg-red-600 rounded-full" />
            <span className="text-[11px] text-muted font-medium">
              {formatViewers(viewersCount, language)}
            </span>
          </div>
        )}
      </button>
      {tooltipPos && (
        <div
          role="tooltip"
          style={{ position: "fixed", top: tooltipPos.top, left: tooltipPos.left }}
          className="-translate-y-1/2 bg-elevated text-white px-2.5 py-1.5 rounded text-xs z-50 max-w-[280px] shadow-lg border border-border pointer-events-none"
        >
          <div className="font-semibold leading-snug line-clamp-2 break-words">
            {streamTitle || gameName || t("channel.streaming")}
          </div>
          {!isSidebarOpen && (
            <div className="mt-0.5 text-muted">
              {displayName}
              {viewersCount !== undefined && ` • ${formatViewers(viewersCount, language)}`}
            </div>
          )}
          {guestNames && (
            <div className="mt-0.5 text-muted">
              {t("collab.with")} {guestNames}
            </div>
          )}
        </div>
      )}

      {isSidebarOpen && (
        <ChannelActionButtons
          variant="row"
          canAddToGrid={canAddToGrid}
          isInGrid={isInGrid}
          onAddToGrid={onAddToGrid}
          onOpenPopout={onOpenPopout}
          className="absolute top-1/2 right-1 -translate-y-1/2 opacity-0 group-hover/row:opacity-100 transition-opacity"
        />
      )}
    </div>
  );
}
