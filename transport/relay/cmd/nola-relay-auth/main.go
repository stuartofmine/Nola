// SPDX-License-Identifier: AGPL-3.0-only
// Production companion daemon for each RFC-002 stateless relay node:
// runs NATS Auth Callout ($SYS.REQ.USER.AUTH) + encrypted ephemeral HTTP Blob Store (:8081).
package main

import (
	"context"
	"log"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"syscall"
	"time"

	relay "nola.local/relay"
)

func envInt64(name string, fallback int64) int64 {
	raw := os.Getenv(name)
	if raw == "" {
		return fallback
	}
	v, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || v <= 0 {
		return fallback
	}
	return v
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	natsURL := os.Getenv("NATS_URL")
	if natsURL == "" {
		natsURL = "nats://127.0.0.1:4222"
	}
	blobListen := os.Getenv("BLOB_LISTEN")
	if blobListen == "" {
		blobListen = ":8081"
	}
	blobDir := os.Getenv("BLOB_DIR")
	if blobDir == "" {
		blobDir = "/var/lib/nola-blobs"
	}

	authSvc, err := relay.StartAuthCallout(ctx, relay.AuthCalloutConfig{
		NatsURL:       natsURL,
		IssuerSeed:    os.Getenv("NATS_ISSUER_SEED"),
		IssuerPubKey:  os.Getenv("NATS_ISSUER_PUBKEY"),
		TargetAccount: os.Getenv("NATS_USER_ACCOUNT"),
	})
	if err != nil {
		log.Fatalf("[nola-relay-auth] failed to start auth callout: %v", err)
	}
	defer authSvc.Close()

	blobs, err := relay.NewBlobStore(relay.BlobStoreConfig{
		Dir:           blobDir,
		MaxFileBytes:  envInt64("BLOB_MAX_FILE_BYTES", relay.DefaultMaxFileBytes),
		MaxTotalBytes: envInt64("BLOB_MAX_TOTAL_BYTES", relay.DefaultMaxTotalBytes),
		TTL:           time.Duration(envInt64("BLOB_TTL_SECONDS", int64(relay.DefaultBlobTTL.Seconds()))) * time.Second,
	})
	if err != nil {
		log.Fatalf("[nola-relay-auth] failed to start blob store: %v", err)
	}
	blobs.StartSweeper(ctx)

	httpSrv := &http.Server{
		Addr:              blobListen,
		Handler:           blobs.Handler(),
		ReadHeaderTimeout: 10 * time.Second,
	}
	go func() {
		log.Printf("[nola-relay-auth] listening blob store on %s", blobListen)
		if err := httpSrv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
			log.Fatalf("[nola-relay-auth] blob HTTP server error: %v", err)
		}
	}()

	<-ctx.Done()
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	_ = httpSrv.Shutdown(shutdownCtx)
}
