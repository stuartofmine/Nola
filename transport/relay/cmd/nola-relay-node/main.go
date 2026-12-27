// SPDX-License-Identifier: AGPL-3.0-only
// All-in-one real NATS 2.10 + Auth Callout + Encrypted Blob Store + HTTP/WS reverse proxy node.
// Parses a real nats-server.conf (or generates an equivalent config from flags) so local
// multi-node E2E tests exercise the exact official nats-server v2.10 broker & JWT v2 callout.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/nats-io/nats-server/v2/server"
	"github.com/nats-io/nkeys"
	relay "nola.local/relay"
)

func main() {
	listenAddr := flag.String("listen", "127.0.0.1:0", "public HTTP/WS proxy listen address")
	blobDir := flag.String("blob-dir", "", "directory for encrypted ephemeral blobs")
	blobMaxFile := flag.Int64("blob-max-file", relay.DefaultMaxFileBytes, "max single blob bytes")
	blobMaxTotal := flag.Int64("blob-max-total", relay.DefaultMaxTotalBytes, "max total blob bytes")
	blobTTLSec := flag.Int64("blob-ttl-sec", int64(relay.DefaultBlobTTL.Seconds()), "blob TTL seconds")
	allowedOrigins := flag.String("allowed-origins", "https://app.nola.top", "comma-separated WebSocket allowed_origins")
	configTemplate := flag.String("nats-conf", "", "optional path to real nats-server.conf to parse/validate")
	flag.Parse()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	workDir := *blobDir
	if workDir == "" {
		var err error
		workDir, err = os.MkdirTemp("", "nola-relay-node-*")
		if err != nil {
			log.Fatalf("mkdirtemp: %v", err)
		}
		defer os.RemoveAll(workDir)
	}
	if err := os.MkdirAll(workDir, 0o700); err != nil {
		log.Fatalf("mkdir blob dir: %v", err)
	}

	kp, err := nkeys.CreateAccount()
	if err != nil {
		log.Fatalf("create account nkey: %v", err)
	}
	issuerSeed, err := kp.Seed()
	if err != nil {
		log.Fatalf("account seed: %v", err)
	}
	issuerPub, err := kp.PublicKey()
	if err != nil {
		log.Fatalf("account pubkey: %v", err)
	}
	authPass := "nola_local_auth_svc_pass"

	// Pick free loopback ports for NATS TCP and NATS WebSocket.
	natsPort := pickFreePort()
	wsPort := pickFreePort()

	var origins []string
	for _, o := range strings.Split(*allowedOrigins, ",") {
		if t := strings.TrimSpace(o); t != "" {
			origins = append(origins, fmt.Sprintf("%q", t))
		}
	}

	confPath := filepath.Join(workDir, "nats-server.conf")
	if *configTemplate != "" {
		raw, err := os.ReadFile(*configTemplate)
		if err != nil {
			log.Fatalf("read nats-conf template: %v", err)
		}
		// Validate that the production nats-server.conf parses cleanly with real nats-server v2.10!
		os.Setenv("AUTH_SVC_PASS", authPass)
		os.Setenv("NATS_ISSUER_PUBKEY", issuerPub)
		tmpValidate := filepath.Join(workDir, "validate.conf")
		if err := os.WriteFile(tmpValidate, raw, 0o600); err != nil {
			log.Fatalf("write validate conf: %v", err)
		}
		if _, err := server.ProcessConfigFile(tmpValidate); err != nil {
			log.Fatalf("production nats-server.conf failed nats-server v2.10 validation: %v", err)
		}
	}

	confBody := fmt.Sprintf(`
host: "127.0.0.1"
port: %d
max_payload: 4MB
max_connections: 4096
write_deadline: "10s"

websocket {
    host: "127.0.0.1"
    port: %d
    no_tls: true
    compression: false
    allowed_origins: [%s]
}

accounts {
    SYS: {}
    AUTH_SYS: {
        users: [
            { user: "auth_svc", password: "%s" }
        ]
    }
    NOLA_USERS: {}
}

system_account: SYS

authorization {
    auth_callout {
        issuer: "%s"
        auth_users: ["auth_svc"]
        account: AUTH_SYS
    }
}
`, natsPort, wsPort, strings.Join(origins, ", "), authPass, issuerPub)

	if err := os.WriteFile(confPath, []byte(confBody), 0o600); err != nil {
		log.Fatalf("write nats conf: %v", err)
	}
	opts, err := server.ProcessConfigFile(confPath)
	if err != nil {
		log.Fatalf("parse nats conf: %v", err)
	}
	ns, err := server.NewServer(opts)
	if err != nil {
		log.Fatalf("new nats server: %v", err)
	}
	go ns.Start()
	if !ns.ReadyForConnections(10 * time.Second) {
		log.Fatalf("nats server not ready")
	}
	defer ns.Shutdown()

	authSvc, err := relay.StartAuthCallout(ctx, relay.AuthCalloutConfig{
		NatsURL:       fmt.Sprintf("nats://auth_svc:%s@127.0.0.1:%d", authPass, natsPort),
		IssuerSeed:    string(issuerSeed),
		IssuerPubKey:  issuerPub,
		TargetAccount: "NOLA_USERS",
	})
	if err != nil {
		log.Fatalf("start auth callout: %v", err)
	}
	defer authSvc.Close()

	blobs, err := relay.NewBlobStore(relay.BlobStoreConfig{
		Dir:           filepath.Join(workDir, "blobs"),
		MaxFileBytes:  *blobMaxFile,
		MaxTotalBytes: *blobMaxTotal,
		TTL:           time.Duration(*blobTTLSec) * time.Second,
	})
	if err != nil {
		log.Fatalf("new blob store: %v", err)
	}
	blobs.StartSweeper(ctx)

	wsTarget, _ := url.Parse(fmt.Sprintf("http://127.0.0.1:%d", wsPort))
	wsProxy := httputil.NewSingleHostReverseProxy(wsTarget)
	blobHandler := blobs.Handler()

	mux := http.NewServeMux()
	mux.HandleFunc("/ws", func(w http.ResponseWriter, r *http.Request) {
		wsProxy.ServeHTTP(w, r)
	})
	mux.Handle("/blobs/", blobHandler)
	mux.Handle("/healthz", blobHandler)

	ln, err := net.Listen("tcp", *listenAddr)
	if err != nil {
		log.Fatalf("listen %s: %v", *listenAddr, err)
	}
	httpSrv := &http.Server{
		Handler:           mux,
		ReadHeaderTimeout: 10 * time.Second,
	}
	go func() {
		if err := httpSrv.Serve(ln); err != nil && err != http.ErrServerClosed {
			log.Printf("http proxy stopped: %v", err)
		}
	}()

	addr := ln.Addr().String()
	ready := map[string]any{
		"event":     "ready",
		"http_base": "http://" + addr,
		"ws_url":    "ws://" + addr + "/ws",
		"nats_port": natsPort,
		"ws_port":   wsPort,
		"blob_dir":  filepath.Join(workDir, "blobs"),
	}
	enc, _ := json.Marshal(ready)
	fmt.Println(string(enc))

	<-ctx.Done()
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	_ = httpSrv.Shutdown(shutdownCtx)
}

func pickFreePort() int {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		log.Fatalf("pickFreePort: %v", err)
	}
	defer ln.Close()
	return ln.Addr().(*net.TCPAddr).Port
}
