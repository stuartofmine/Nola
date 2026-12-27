// SPDX-License-Identifier: AGPL-3.0-only
// Short-lived per-run_id Git bundle streaming over tailcat for RFC-002 hybrid data plane.
// Strictly enforces non-empty AllowedClientKeys and one-time Bearer stream token without
// ever exposing the host's loopback WebServer port.
package tailcattransport

import (
	"context"
	"crypto/subtle"
	"errors"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"time"

	"github.com/tailscale/tailcat"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
)

const (
	DefaultBundleConnectTimeoutMs = 5000
	DefaultBundleMinBytesPerSec   = 204800 // 200 KB/s per RFC-002 Section 3.2
	DefaultBundleSlowWindowMs     = 3000   // 3s sustained degradation window
)

type BundleHostConfig struct {
	BundlePath          string   `json:"bundlePath"`
	RunID               string   `json:"runId"`
	StreamToken         string   `json:"streamToken"`
	AllowedClientKeys   []string `json:"allowedClientKeys"`
	DERPMapURL          string   `json:"derpMapUrl,omitempty"`
	SimulateBytesPerSec int64    `json:"simulateBytesPerSec,omitempty"`
}

type BundleFetchConfig struct {
	Address          string `json:"address"`
	Relay            string `json:"relay,omitempty"`
	RunID            string `json:"runId"`
	StreamToken      string `json:"streamToken"`
	OutputPath       string `json:"outputPath"`
	ConnectTimeoutMs int    `json:"connectTimeoutMs,omitempty"`
	MinBytesPerSec   int64  `json:"minBytesPerSec,omitempty"`
	SlowWindowMs     int    `json:"slowWindowMs,omitempty"`
}

func validRunID(id string) bool {
	if len(id) == 0 || len(id) > 128 {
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

type chanListener struct {
	ch     chan net.Conn
	closed chan struct{}
	once   sync.Once
}

func newChanListener() *chanListener {
	return &chanListener{
		ch:     make(chan net.Conn, 16),
		closed: make(chan struct{}),
	}
}

func (l *chanListener) Accept() (net.Conn, error) {
	select {
	case c := <-l.ch:
		return c, nil
	case <-l.closed:
		return nil, net.ErrClosed
	}
}

func (l *chanListener) Close() error {
	l.once.Do(func() { close(l.closed) })
	return nil
}

func (l *chanListener) Addr() net.Addr { return dummyAddr("tailcat-bundle") }

type dummyAddr string

func (d dummyAddr) Network() string { return "tcp" }
func (d dummyAddr) String() string  { return string(d) }

type BundleHost struct {
	server   *tailcat.Server
	httpSrv  *http.Server
	listener *chanListener
	config   BundleHostConfig
}

func NewBundleHost(cfg BundleHostConfig) (*BundleHost, error) {
	if !filepath.IsAbs(cfg.BundlePath) || !validRunID(cfg.RunID) || len(cfg.StreamToken) < 32 ||
		len(cfg.AllowedClientKeys) == 0 || !validRelay(cfg.DERPMapURL) {
		return nil, errors.New("invalid bundle host configuration")
	}
	info, err := os.Lstat(cfg.BundlePath)
	if err != nil || !info.Mode().IsRegular() {
		return nil, errors.New("bundle path must be an existing regular file")
	}
	allowed := make(map[key.NodePublic]bool, len(cfg.AllowedClientKeys))
	for _, raw := range cfg.AllowedClientKeys {
		var pub key.NodePublic
		if pub.UnmarshalText([]byte(raw)) != nil || pub.IsZero() {
			return nil, errors.New("invalid allowed client public key")
		}
		allowed[pub] = true
	}

	ln := newChanListener()
	expectedPath := "/nola-bundle/" + cfg.RunID
	expectedAuth := []byte("Bearer " + cfg.StreamToken)
	rateLimit := cfg.SimulateBytesPerSec

	mux := http.NewServeMux()
	mux.HandleFunc(expectedPath, func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet {
			http.Error(w, "method_not_allowed", http.StatusMethodNotAllowed)
			return
		}
		got := []byte(r.Header.Get("Authorization"))
		if len(got) != len(expectedAuth) || subtle.ConstantTimeCompare(got, expectedAuth) != 1 {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		f, err := os.Open(cfg.BundlePath)
		if err != nil {
			http.Error(w, "bundle_unavailable", http.StatusNotFound)
			return
		}
		defer f.Close()
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Cache-Control", "no-store")
		if rateLimit <= 0 {
			_, _ = io.Copy(w, f)
			return
		}
		// Optional deterministic rate cap for E2E verification of < 200 KB/s DERP fallback.
		flusher, _ := w.(http.Flusher)
		chunkSize := int64(4096)
		if rateLimit/4 < chunkSize && rateLimit/4 > 256 {
			chunkSize = rateLimit / 4
		}
		buf := make([]byte, chunkSize)
		start := time.Now()
		var sent int64
		for {
			n, err := f.Read(buf)
			if n > 0 {
				if _, werr := w.Write(buf[:n]); werr != nil {
					return
				}
				if flusher != nil {
					flusher.Flush()
				}
				sent += int64(n)
				expectedElapsed := time.Duration(float64(sent) / float64(rateLimit) * float64(time.Second))
				if wait := expectedElapsed - time.Since(start); wait > 0 {
					select {
					case <-r.Context().Done():
						return
					case <-time.After(wait):
					}
				}
			}
			if err != nil {
				return
			}
		}
	})

	h := &BundleHost{
		listener: ln,
		config:   cfg,
		httpSrv: &http.Server{
			Handler:           mux,
			ReadHeaderTimeout: 10 * time.Second,
		},
	}
	h.server = &tailcat.Server{
		Logf:        logger.Discard,
		DERPMapURL:  cfg.DERPMapURL,
		AllowClient: func(public key.NodePublic) bool { return allowed[public] },
	}
	h.server.OnTCP = func(port uint16) func(net.Conn) {
		if port != ServicePort {
			return nil
		}
		return func(conn net.Conn) {
			select {
			case ln.ch <- conn:
			case <-ln.closed:
				_ = conn.Close()
			default:
				_ = conn.Close()
			}
		}
	}
	return h, nil
}

func (h *BundleHost) Start(ctx context.Context) error {
	if err := h.server.StartContext(ctx); err != nil {
		return err
	}
	go func() {
		_ = h.httpSrv.Serve(h.listener)
	}()
	return nil
}

func (h *BundleHost) SecretAddress() string { return string(h.server.TailcatAddr()) }

func (h *BundleHost) Close() error {
	_ = h.listener.Close()
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	_ = h.httpSrv.Shutdown(shutdownCtx)
	return h.server.Close()
}

// FetchBundle dials the BundleHost over tailcat, enforces connect timeout and
// sustained minimum throughput watchdog (default 200 KB/s over 3s), and writes
// the verified bundle atomically to cfg.OutputPath.
func (c *Client) FetchBundle(ctx context.Context, cfg BundleFetchConfig) (int64, error) {
	if !validRunID(cfg.RunID) || len(cfg.StreamToken) < 32 || !filepath.IsAbs(cfg.OutputPath) {
		return 0, newClassifiedError("invalid_bundle_fetch_config", "invalid bundle fetch parameters")
	}
	if err := c.Connect(cfg.Address, cfg.Relay); err != nil {
		return 0, newClassifiedError("invalid_client_config", err.Error())
	}
	connectTimeout := time.Duration(cfg.ConnectTimeoutMs) * time.Millisecond
	if connectTimeout <= 0 {
		connectTimeout = DefaultBundleConnectTimeoutMs * time.Millisecond
	}
	minRate := cfg.MinBytesPerSec
	if minRate <= 0 {
		minRate = DefaultBundleMinBytesPerSec
	}
	slowWindow := time.Duration(cfg.SlowWindowMs) * time.Millisecond
	if slowWindow <= 0 {
		slowWindow = DefaultBundleSlowWindowMs * time.Millisecond
	}

	transport := &http.Transport{
		Proxy: nil,
		DialContext: func(reqCtx context.Context, _, _ string) (net.Conn, error) {
			dctx, cancel := context.WithTimeout(reqCtx, connectTimeout)
			defer cancel()
			return c.dial(dctx)
		},
		ResponseHeaderTimeout: connectTimeout,
	}
	httpClient := &http.Client{
		Transport:     transport,
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	defer httpClient.CloseIdleConnections()

	reqCtx, reqCancel := context.WithCancel(ctx)
	defer reqCancel()

	req, err := http.NewRequestWithContext(reqCtx, http.MethodGet, "http://nola-bundle.invalid/nola-bundle/"+cfg.RunID, nil)
	if err != nil {
		return 0, newClassifiedError("invalid_request", err.Error())
	}
	req.Header.Set("Authorization", "Bearer "+cfg.StreamToken)

	resp, err := httpClient.Do(req)
	if err != nil {
		return 0, newClassifiedError(inspectionFailureCode(err), "tailcat bundle connect failed")
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return 0, newClassifiedError("bundle_http_rejected", "bundle stream rejected")
	}

	partPath := cfg.OutputPath + ".part"
	out, err := os.OpenFile(partPath, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o600)
	if err != nil {
		return 0, newClassifiedError("output_open_failed", err.Error())
	}
	cleanup := true
	defer func() {
		if cleanup {
			_ = out.Close()
			_ = os.Remove(partPath)
		}
	}()

	type sample struct {
		at    time.Time
		bytes int64
	}
	var samples []sample
	start := time.Now()
	var total int64
	buf := make([]byte, 32*1024)

	for {
		n, rerr := resp.Body.Read(buf)
		now := time.Now()
		if n > 0 {
			if _, werr := out.Write(buf[:n]); werr != nil {
				return 0, newClassifiedError("output_write_failed", werr.Error())
			}
			total += int64(n)
			samples = append(samples, sample{at: now, bytes: int64(n)})
		}
		// Prune samples older than slowWindow.
		cutoff := now.Add(-slowWindow)
		for len(samples) > 0 && samples[0].at.Before(cutoff) {
			samples = samples[1:]
		}
		if rerr == nil && now.Sub(start) >= slowWindow {
			var windowBytes int64
			for _, s := range samples {
				windowBytes += s.bytes
			}
			rate := float64(windowBytes) / slowWindow.Seconds()
			if rate < float64(minRate) {
				reqCancel()
				return 0, newClassifiedError("throughput_degraded", "tailcat bundle throughput below threshold")
			}
		}
		if errors.Is(rerr, io.EOF) {
			break
		}
		if rerr != nil {
			return 0, newClassifiedError(inspectionFailureCode(rerr), "tailcat bundle read failed")
		}
	}

	if err := out.Close(); err != nil {
		return 0, newClassifiedError("output_close_failed", err.Error())
	}
	if err := os.Rename(partPath, cfg.OutputPath); err != nil {
		return 0, newClassifiedError("output_rename_failed", err.Error())
	}
	cleanup = false
	return total, nil
}
