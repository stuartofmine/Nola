// SPDX-License-Identifier: AGPL-3.0-only
// Companion encrypted ephemeral HTTP Blob Store for RFC-002 P2P fallback.
package relay

import (
	"container/list"
	"context"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

const (
	DefaultMaxFileBytes  int64 = 64*1024*1024 + 4096    // 64 MiB plaintext + E2EE framing headroom
	DefaultMaxTotalBytes int64 = 8 * 1024 * 1024 * 1024 // 8 GiB
	DefaultBlobTTL             = 6 * time.Hour
)

type BlobStoreConfig struct {
	Dir           string
	MaxFileBytes  int64
	MaxTotalBytes int64
	TTL           time.Duration
}

type blobEntry struct {
	key        string
	path       string
	size       int64
	createdAt  time.Time
	lastAccess time.Time
	elem       *list.Element
}

// BlobStore manages statelessly-authenticated, room-isolated encrypted ephemeral blobs
// with strict per-file size, TTL, and global LRU disk caps.
type BlobStore struct {
	dir           string
	maxFileBytes  int64
	maxTotalBytes int64
	ttl           time.Duration

	mu         sync.Mutex
	totalBytes int64
	entries    map[string]*blobEntry
	lru        *list.List // front = oldest, back = newest
}

func NewBlobStore(cfg BlobStoreConfig) (*BlobStore, error) {
	if strings.TrimSpace(cfg.Dir) == "" {
		return nil, errors.New("missing BLOB_DIR")
	}
	if cfg.MaxFileBytes <= 0 {
		cfg.MaxFileBytes = DefaultMaxFileBytes
	}
	if cfg.MaxTotalBytes <= 0 {
		cfg.MaxTotalBytes = DefaultMaxTotalBytes
	}
	if cfg.TTL <= 0 {
		cfg.TTL = DefaultBlobTTL
	}
	if err := os.MkdirAll(cfg.Dir, 0o700); err != nil {
		return nil, err
	}
	bs := &BlobStore{
		dir:           cfg.Dir,
		maxFileBytes:  cfg.MaxFileBytes,
		maxTotalBytes: cfg.MaxTotalBytes,
		ttl:           cfg.TTL,
		entries:       make(map[string]*blobEntry),
		lru:           list.New(),
	}
	bs.hydrateExisting()
	return bs, nil
}

func (b *BlobStore) hydrateExisting() {
	now := time.Now()
	rooms, err := os.ReadDir(b.dir)
	if err != nil {
		return
	}
	for _, r := range rooms {
		if !r.IsDir() {
			continue
		}
		roomID := r.Name()
		if _, err := DecodeRoomPublicKey(roomID); err != nil {
			continue
		}
		roomDir := filepath.Join(b.dir, roomID)
		files, err := os.ReadDir(roomDir)
		if err != nil {
			continue
		}
		for _, f := range files {
			if f.IsDir() || strings.HasPrefix(f.Name(), ".tmp-") {
				continue
			}
			info, err := f.Info()
			if err != nil || !info.Mode().IsRegular() {
				continue
			}
			fullPath := filepath.Join(roomDir, f.Name())
			if now.Sub(info.ModTime()) > b.ttl {
				_ = os.Remove(fullPath)
				continue
			}
			key := roomID + "/" + f.Name()
			entry := &blobEntry{
				key:        key,
				path:       fullPath,
				size:       info.Size(),
				createdAt:  info.ModTime(),
				lastAccess: info.ModTime(),
			}
			entry.elem = b.lru.PushBack(entry)
			b.entries[key] = entry
			b.totalBytes += info.Size()
		}
	}
	b.evictToBudgetLocked(0)
}

func (b *BlobStore) StartSweeper(ctx context.Context) {
	go func() {
		ticker := time.NewTicker(60 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				b.SweepExpired()
			}
		}
	}()
}

func (b *BlobStore) SweepExpired() {
	now := time.Now()
	b.mu.Lock()
	defer b.mu.Unlock()
	for e := b.lru.Front(); e != nil; {
		next := e.Next()
		entry := e.Value.(*blobEntry)
		if now.Sub(entry.createdAt) >= b.ttl {
			b.removeLocked(entry)
		}
		e = next
	}
}

func (b *BlobStore) removeLocked(entry *blobEntry) {
	if entry.elem != nil {
		b.lru.Remove(entry.elem)
		entry.elem = nil
	}
	delete(b.entries, entry.key)
	b.totalBytes -= entry.size
	if b.totalBytes < 0 {
		b.totalBytes = 0
	}
	_ = os.Remove(entry.path)
}

func (b *BlobStore) evictToBudgetLocked(incoming int64) {
	for b.totalBytes+incoming > b.maxTotalBytes {
		front := b.lru.Front()
		if front == nil {
			break
		}
		entry := front.Value.(*blobEntry)
		b.removeLocked(entry)
	}
}

func validBlobID(id string) bool {
	if len(id) == 0 || len(id) > 96 || id == "." || id == ".." {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		if !((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-') {
			return false
		}
	}
	return true
}

// Handler returns an http.Handler serving /healthz and /blobs/{room_id}/{blob_id}.
func (b *BlobStore) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/healthz", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Access-Control-Allow-Origin", "*")
		w.Header().Set("Cache-Control", "no-store")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte("ok"))
	})
	mux.HandleFunc("/blobs/", b.handleBlob)
	return mux
}

func (b *BlobStore) handleBlob(w http.ResponseWriter, r *http.Request) {
	trimmed := strings.TrimPrefix(r.URL.Path, "/blobs/")
	parts := strings.Split(trimmed, "/")
	if len(parts) != 2 {
		http.Error(w, "invalid_blob_path", http.StatusBadRequest)
		return
	}
	roomID, blobID := parts[0], parts[1]
	if _, err := DecodeRoomPublicKey(roomID); err != nil {
		http.Error(w, "invalid_room_id", http.StatusBadRequest)
		return
	}
	if !validBlobID(blobID) {
		http.Error(w, "invalid_blob_id", http.StatusBadRequest)
		return
	}

	authHdr := strings.TrimSpace(r.Header.Get("Authorization"))
	if !strings.HasPrefix(authHdr, "Bearer ") {
		http.Error(w, "missing_bearer_token", http.StatusUnauthorized)
		return
	}
	env, err := ParseAuthEnvelope(strings.TrimPrefix(authHdr, "Bearer "))
	if err != nil {
		http.Error(w, err.Error(), http.StatusUnauthorized)
		return
	}
	role, err := VerifyBlobAuthEnvelope(env, r.Method, roomID, blobID, time.Now())
	if err != nil {
		status := http.StatusForbidden
		if strings.HasPrefix(err.Error(), "protocol_upgrade_required") {
			status = http.StatusUpgradeRequired
		}
		http.Error(w, err.Error(), status)
		return
	}

	if role == "worker" && strings.HasPrefix(blobID, "b_wrk_") && !strings.HasPrefix(blobID, "b_"+env.DeviceID+"_") {
		http.Error(w, "blob_device_scope_denied", http.StatusForbidden)
		return
	}

	switch r.Method {
	case http.MethodPut:
		if role != "desktop" && role != "worker" {
			http.Error(w, "blob_write_forbidden_for_role", http.StatusForbidden)
			return
		}
		b.handlePut(w, r, roomID, blobID)
	case http.MethodGet:
		b.handleGet(w, r, roomID, blobID)
	case http.MethodDelete:
		if role != "desktop" && role != "worker" {
			http.Error(w, "blob_delete_forbidden_for_role", http.StatusForbidden)
			return
		}
		b.handleDelete(w, roomID, blobID)
	default:
		http.Error(w, "method_not_allowed", http.StatusMethodNotAllowed)
	}
}

func (b *BlobStore) handlePut(w http.ResponseWriter, r *http.Request, roomID, blobID string) {
	if r.ContentLength > b.maxFileBytes || r.ContentLength > b.maxTotalBytes {
		http.Error(w, "payload_too_large", http.StatusRequestEntityTooLarge)
		return
	}
	roomDir := filepath.Join(b.dir, roomID)
	if err := os.MkdirAll(roomDir, 0o700); err != nil {
		http.Error(w, "storage_error", http.StatusInternalServerError)
		return
	}
	tmp, err := os.CreateTemp(roomDir, ".tmp-*")
	if err != nil {
		http.Error(w, "storage_error", http.StatusInternalServerError)
		return
	}
	tmpName := tmp.Name()
	cleanupTmp := true
	defer func() {
		if cleanupTmp {
			_ = tmp.Close()
			_ = os.Remove(tmpName)
		}
	}()

	limit := b.maxFileBytes
	if b.maxTotalBytes < limit {
		limit = b.maxTotalBytes
	}
	limited := io.LimitReader(r.Body, limit+1)
	written, err := io.Copy(tmp, limited)
	if err != nil {
		http.Error(w, "read_error", http.StatusBadRequest)
		return
	}
	if written > limit {
		http.Error(w, "payload_too_large", http.StatusRequestEntityTooLarge)
		return
	}
	if err := tmp.Close(); err != nil {
		http.Error(w, "storage_error", http.StatusInternalServerError)
		return
	}

	key := roomID + "/" + blobID
	finalPath := filepath.Join(roomDir, blobID)
	now := time.Now()

	b.mu.Lock()
	if existing, ok := b.entries[key]; ok {
		b.removeLocked(existing)
	}
	b.evictToBudgetLocked(written)
	if err := os.Rename(tmpName, finalPath); err != nil {
		b.mu.Unlock()
		http.Error(w, "storage_error", http.StatusInternalServerError)
		return
	}
	cleanupTmp = false
	entry := &blobEntry{
		key:        key,
		path:       finalPath,
		size:       written,
		createdAt:  now,
		lastAccess: now,
	}
	entry.elem = b.lru.PushBack(entry)
	b.entries[key] = entry
	b.totalBytes += written
	b.mu.Unlock()

	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(http.StatusCreated)
	_, _ = w.Write([]byte(`{"ok":true}`))
}

func (b *BlobStore) handleGet(w http.ResponseWriter, r *http.Request, roomID, blobID string) {
	key := roomID + "/" + blobID
	now := time.Now()

	b.mu.Lock()
	entry, ok := b.entries[key]
	if !ok {
		b.mu.Unlock()
		http.Error(w, "not_found", http.StatusNotFound)
		return
	}
	if now.Sub(entry.createdAt) >= b.ttl {
		b.removeLocked(entry)
		b.mu.Unlock()
		http.Error(w, "not_found", http.StatusNotFound)
		return
	}
	entry.lastAccess = now
	b.lru.MoveToBack(entry.elem)
	path := entry.path
	b.mu.Unlock()

	f, err := os.Open(path)
	if err != nil {
		http.Error(w, "not_found", http.StatusNotFound)
		return
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() {
		http.Error(w, "not_found", http.StatusNotFound)
		return
	}
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Header().Set("Cache-Control", "no-store")
	http.ServeContent(w, r, blobID, info.ModTime(), f)
}

func (b *BlobStore) handleDelete(w http.ResponseWriter, roomID, blobID string) {
	key := roomID + "/" + blobID
	b.mu.Lock()
	if entry, ok := b.entries[key]; ok {
		b.removeLocked(entry)
	}
	b.mu.Unlock()
	w.WriteHeader(http.StatusNoContent)
}

// Stats returns current stored blob count and total bytes (for diagnostics/E2E).
func (b *BlobStore) Stats() (count int, totalBytes int64) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return len(b.entries), b.totalBytes
}
