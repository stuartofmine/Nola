// SPDX-License-Identifier: AGPL-3.0-only
// Package relay implements the 100% stateless NATS Auth Callout service and
// companion encrypted ephemeral HTTP Blob Store defined in RFC-002.
package relay

import (
	"context"
	"crypto/ed25519"
	"encoding/base32"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"math"
	"strings"
	"sync"
	"time"

	"github.com/nats-io/jwt/v2"
	"github.com/nats-io/nats.go"
	"github.com/nats-io/nkeys"
)

const (
	SupportedProto       = 1
	MaxClockSkewMs       = 60_000
	UserJWTTTL           = time.Hour
	MaxUserSubs          = 64
	MaxUserPayloadBytes  = 4 * 1024 * 1024
	DefaultTargetAccount = "NOLA_USERS"
)

var base32LowerNoPad = base32.NewEncoding("abcdefghijklmnopqrstuvwxyz234567").WithPadding(base32.NoPadding)

// AuthEnvelope is serialized as Base64UrlNoPad UTF-8 JSON inside NATS CONNECT auth_token
// and HTTP Authorization: Bearer <token>.
type AuthEnvelope struct {
	Proto     int    `json:"proto"`
	Role      string `json:"role"`
	RoomID    string `json:"room_id"`
	DeviceID  string `json:"device_id"`
	TsMs      int64  `json:"ts_ms,omitempty"`
	Nonce     string `json:"nonce,omitempty"`
	Sig       string `json:"sig,omitempty"`
	CapTicket string `json:"cap_ticket,omitempty"`
}

// CapTicketPayload is signed offline by desktop_sign_sk for mobile and worker devices.
type CapTicketPayload struct {
	V        int    `json:"v"`
	RoomID   string `json:"room_id"`
	Role     string `json:"role"`
	DeviceID string `json:"device_id"`
	Exp      int64  `json:"exp"`
	Epoch    uint64 `json:"epoch"`
}

// DecodeRoomPublicKey deterministically extracts the 32-byte Ed25519 desktop signing public key
// from a 52-character lowercase Base32 room_id.
func DecodeRoomPublicKey(roomID string) (ed25519.PublicKey, error) {
	if len(roomID) != 52 {
		return nil, errors.New("invalid_room_id_length")
	}
	for i := 0; i < len(roomID); i++ {
		c := roomID[i]
		if !((c >= 'a' && c <= 'z') || (c >= '2' && c <= '7')) {
			return nil, errors.New("invalid_room_id_chars")
		}
	}
	raw, err := base32LowerNoPad.DecodeString(roomID)
	if err != nil || len(raw) != ed25519.PublicKeySize {
		return nil, errors.New("invalid_room_id_decode")
	}
	return ed25519.PublicKey(raw), nil
}

// EncodeRoomID returns the canonical 52-char lowercase Base32 room_id for a 32-byte Ed25519 public key.
func EncodeRoomID(pub ed25519.PublicKey) (string, error) {
	if len(pub) != ed25519.PublicKeySize {
		return "", errors.New("invalid_ed25519_pubkey")
	}
	return base32LowerNoPad.EncodeToString(pub), nil
}

func validDeviceID(id string) bool {
	if len(id) == 0 || len(id) > 64 {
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

func validNonce(nonce string) bool {
	if len(nonce) == 0 || len(nonce) > 64 {
		return false
	}
	for i := 0; i < len(nonce); i++ {
		c := nonce[i]
		if c < 0x21 || c > 0x7e {
			return false
		}
	}
	return true
}

// ParseAuthEnvelope decodes a Base64UrlNoPad (or raw JSON) auth_token string.
func ParseAuthEnvelope(raw string) (*AuthEnvelope, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" || len(raw) > 8192 {
		return nil, errors.New("invalid_auth_token_size")
	}
	var data []byte
	if strings.HasPrefix(raw, "{") {
		data = []byte(raw)
	} else {
		var err error
		data, err = base64.RawURLEncoding.DecodeString(raw)
		if err != nil {
			return nil, errors.New("invalid_auth_token_encoding")
		}
	}
	var env AuthEnvelope
	if err := json.Unmarshal(data, &env); err != nil {
		return nil, errors.New("invalid_auth_token_json")
	}
	return &env, nil
}

// VerifyCapTicket validates an offline Ed25519-signed capability ticket against desktop_sign_pk.
func VerifyCapTicket(pub ed25519.PublicKey, expectedRoomID, expectedRole, expectedDeviceID, ticket string, nowUnix int64) (*CapTicketPayload, error) {
	parts := strings.Split(ticket, ".")
	if len(parts) != 2 || parts[0] == "" || parts[1] == "" {
		return nil, errors.New("invalid_cap_ticket_format")
	}
	sig, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || len(sig) != ed25519.SignatureSize {
		return nil, errors.New("invalid_cap_ticket_signature_encoding")
	}
	if !ed25519.Verify(pub, []byte(parts[0]), sig) {
		return nil, errors.New("invalid_cap_ticket_signature")
	}
	rawPayload, err := base64.RawURLEncoding.DecodeString(parts[0])
	if err != nil {
		return nil, errors.New("invalid_cap_ticket_payload_encoding")
	}
	var payload CapTicketPayload
	if err := json.Unmarshal(rawPayload, &payload); err != nil {
		return nil, errors.New("invalid_cap_ticket_payload_json")
	}
	if payload.V != 1 {
		return nil, errors.New("unsupported_cap_ticket_version")
	}
	if payload.RoomID != expectedRoomID {
		return nil, errors.New("cap_ticket_room_mismatch")
	}
	if payload.Role != "mobile" && payload.Role != "worker" {
		return nil, errors.New("cap_ticket_invalid_role")
	}
	if expectedRole != "" && payload.Role != expectedRole {
		return nil, errors.New("cap_ticket_role_mismatch")
	}
	if !validDeviceID(payload.DeviceID) {
		return nil, errors.New("cap_ticket_invalid_device_id")
	}
	if expectedDeviceID != "" && payload.DeviceID != expectedDeviceID {
		return nil, errors.New("cap_ticket_device_mismatch")
	}
	if payload.Exp <= nowUnix {
		return nil, errors.New("cap_ticket_expired")
	}
	return &payload, nil
}

const maxCachedDesktopNonces = 16384

type desktopNonceCache struct {
	mu      sync.Mutex
	entries map[string]int64
}

var globalDesktopNonces = &desktopNonceCache{
	entries: make(map[string]int64),
}

func (c *desktopNonceCache) checkAndRecord(scope, roomID, deviceID, nonce string, now time.Time) bool {
	nowMs := now.UnixMilli()
	expiryMs := nowMs + int64(MaxClockSkewMs*2)
	key := scope + ":" + roomID + ":" + deviceID + ":" + nonce

	c.mu.Lock()
	defer c.mu.Unlock()
	if exp, exists := c.entries[key]; exists && exp > nowMs {
		return false
	}
	if len(c.entries) >= maxCachedDesktopNonces {
		for k, exp := range c.entries {
			if exp <= nowMs {
				delete(c.entries, k)
			}
		}
		if len(c.entries) >= maxCachedDesktopNonces {
			// Evict oldest arbitrary entries if still at cap.
			removed := 0
			for k := range c.entries {
				delete(c.entries, k)
				removed++
				if removed >= maxCachedDesktopNonces/4 {
					break
				}
			}
		}
	}
	c.entries[key] = expiryMs
	return true
}

// VerifyNatsAuthEnvelope statelessly verifies a NATS CONNECT auth_token envelope.
func VerifyNatsAuthEnvelope(env *AuthEnvelope, now time.Time) (ed25519.PublicKey, error) {
	if env.Proto != SupportedProto {
		return nil, fmt.Errorf("protocol_upgrade_required: expected proto=%d got=%d", SupportedProto, env.Proto)
	}
	pub, err := DecodeRoomPublicKey(env.RoomID)
	if err != nil {
		return nil, err
	}
	if !validDeviceID(env.DeviceID) {
		return nil, errors.New("invalid_device_id")
	}
	switch env.Role {
	case "desktop":
		if !validNonce(env.Nonce) {
			return nil, errors.New("invalid_nonce")
		}
		skew := math.Abs(float64(now.UnixMilli() - env.TsMs))
		if skew > MaxClockSkewMs {
			return nil, errors.New("desktop_auth_timestamp_out_of_window")
		}
		sig, err := base64.RawURLEncoding.DecodeString(env.Sig)
		if err != nil || len(sig) != ed25519.SignatureSize {
			return nil, errors.New("invalid_desktop_sig_encoding")
		}
		msg := fmt.Sprintf("nola-relay-auth-v1\ndesktop\n%s\n%s\n%d\n%s", env.RoomID, env.DeviceID, env.TsMs, env.Nonce)
		if !ed25519.Verify(pub, []byte(msg), sig) {
			return nil, errors.New("invalid_desktop_signature")
		}
		if !globalDesktopNonces.checkAndRecord("nats", env.RoomID, env.DeviceID, env.Nonce, now) {
			return nil, errors.New("replayed_desktop_nonce")
		}
		return pub, nil
	case "mobile", "worker":
		if _, err := VerifyCapTicket(pub, env.RoomID, env.Role, env.DeviceID, env.CapTicket, now.Unix()); err != nil {
			return nil, err
		}
		return pub, nil
	default:
		return nil, errors.New("unsupported_role")
	}
}

// VerifyBlobAuthEnvelope statelessly verifies an HTTP /blobs/{room_id}/{blob_id} bearer token.
func VerifyBlobAuthEnvelope(env *AuthEnvelope, method, roomID, blobID string, now time.Time) (string, error) {
	if env.Proto != SupportedProto {
		return "", fmt.Errorf("protocol_upgrade_required: expected proto=%d", SupportedProto)
	}
	if env.RoomID != roomID {
		return "", errors.New("room_id_mismatch")
	}
	pub, err := DecodeRoomPublicKey(roomID)
	if err != nil {
		return "", err
	}
	if !validDeviceID(env.DeviceID) {
		return "", errors.New("invalid_device_id")
	}
	switch env.Role {
	case "desktop":
		if !validNonce(env.Nonce) {
			return "", errors.New("invalid_nonce")
		}
		skew := math.Abs(float64(now.UnixMilli() - env.TsMs))
		if skew > MaxClockSkewMs {
			return "", errors.New("desktop_blob_auth_timestamp_out_of_window")
		}
		sig, err := base64.RawURLEncoding.DecodeString(env.Sig)
		if err != nil || len(sig) != ed25519.SignatureSize {
			return "", errors.New("invalid_desktop_sig_encoding")
		}
		msg := fmt.Sprintf("nola-relay-blob-v1\n%s\n%s\n%s\n%d\n%s", method, roomID, blobID, env.TsMs, env.Nonce)
		if !ed25519.Verify(pub, []byte(msg), sig) {
			return "", errors.New("invalid_desktop_signature")
		}
		if !globalDesktopNonces.checkAndRecord("blob:"+method+":"+blobID, roomID, env.DeviceID, env.Nonce, now) {
			return "", errors.New("replayed_desktop_nonce")
		}
		return "desktop", nil
	case "mobile", "worker":
		if _, err := VerifyCapTicket(pub, roomID, env.Role, env.DeviceID, env.CapTicket, now.Unix()); err != nil {
			return "", err
		}
		return env.Role, nil
	default:
		return "", errors.New("unsupported_role")
	}
}

// AuthCalloutConfig configures the stateless NATS Auth Callout responder.
type AuthCalloutConfig struct {
	NatsURL       string
	IssuerSeed    string
	IssuerPubKey  string
	TargetAccount string
}

// AuthCalloutService handles $SYS.REQ.USER.AUTH requests statelessly.
type AuthCalloutService struct {
	issuerKP      nkeys.KeyPair
	targetAccount string
	conn          *nats.Conn
	sub           *nats.Subscription
}

// StartAuthCallout connects to NATS and subscribes to $SYS.REQ.USER.AUTH.
func StartAuthCallout(ctx context.Context, cfg AuthCalloutConfig) (*AuthCalloutService, error) {
	if strings.TrimSpace(cfg.IssuerSeed) == "" {
		return nil, errors.New("missing NATS_ISSUER_SEED")
	}
	kp, err := nkeys.FromSeed([]byte(strings.TrimSpace(cfg.IssuerSeed)))
	if err != nil {
		return nil, fmt.Errorf("invalid NATS_ISSUER_SEED: %w", err)
	}
	pub, err := kp.PublicKey()
	if err != nil {
		return nil, fmt.Errorf("derive issuer pubkey: %w", err)
	}
	if cfg.IssuerPubKey != "" && strings.TrimSpace(cfg.IssuerPubKey) != pub {
		return nil, errors.New("NATS_ISSUER_PUBKEY does not match NATS_ISSUER_SEED")
	}
	account := strings.TrimSpace(cfg.TargetAccount)
	if account == "" {
		account = DefaultTargetAccount
	}

	var nc *nats.Conn
	deadline := time.Now().Add(15 * time.Second)
	for {
		nc, err = nats.Connect(cfg.NatsURL,
			nats.Name("nola-relay-auth"),
			nats.MaxReconnects(-1),
			nats.ReconnectWait(500*time.Millisecond),
		)
		if err == nil {
			break
		}
		if ctx.Err() != nil || time.Now().After(deadline) {
			return nil, fmt.Errorf("connect to nats %s: %w", cfg.NatsURL, err)
		}
		time.Sleep(150 * time.Millisecond)
	}

	svc := &AuthCalloutService{
		issuerKP:      kp,
		targetAccount: account,
		conn:          nc,
	}
	sub, err := nc.Subscribe("$SYS.REQ.USER.AUTH", svc.handleMessage)
	if err != nil {
		nc.Close()
		return nil, fmt.Errorf("subscribe $SYS.REQ.USER.AUTH: %w", err)
	}
	if err := nc.Flush(); err != nil {
		nc.Close()
		return nil, fmt.Errorf("flush auth subscription: %w", err)
	}
	svc.sub = sub
	return svc, nil
}

func (s *AuthCalloutService) Close() {
	if s.sub != nil {
		_ = s.sub.Unsubscribe()
	}
	if s.conn != nil {
		s.conn.Close()
	}
}

func (s *AuthCalloutService) handleMessage(msg *nats.Msg) {
	req, err := jwt.DecodeAuthorizationRequestClaims(string(msg.Data))
	if err != nil {
		log.Printf("[auth-callout] malformed authorization request: %v", err)
		return
	}
	resp := jwt.NewAuthorizationResponseClaims(req.UserNkey)
	resp.Audience = req.Server.ID

	userJWT, authErr := s.authorize(req, time.Now())
	if authErr != nil {
		resp.Error = authErr.Error()
	} else {
		resp.Jwt = userJWT
	}

	encoded, err := resp.Encode(s.issuerKP)
	if err != nil {
		log.Printf("[auth-callout] encode authorization response failed: %v", err)
		return
	}
	if err := msg.Respond([]byte(encoded)); err != nil {
		log.Printf("[auth-callout] respond failed: %v", err)
	}
}

func (s *AuthCalloutService) authorize(req *jwt.AuthorizationRequestClaims, now time.Time) (string, error) {
	rawToken := req.ConnectOptions.Token
	if rawToken == "" {
		return "", errors.New("missing_auth_token")
	}
	env, err := ParseAuthEnvelope(rawToken)
	if err != nil {
		return "", err
	}
	if _, err := VerifyNatsAuthEnvelope(env, now); err != nil {
		return "", err
	}

	uc := jwt.NewUserClaims(req.UserNkey)
	uc.Audience = s.targetAccount
	uc.Name = fmt.Sprintf("%s:%s:%s", env.Role, env.RoomID, env.DeviceID)
	uc.Expires = now.Add(UserJWTTTL).Unix()
	uc.Limits.Subs = MaxUserSubs
	uc.Limits.Data = -1
	uc.Limits.Payload = MaxUserPayloadBytes

	prefix := "nola.r." + env.RoomID
	switch env.Role {
	case "desktop":
		uc.Pub.Allow.Add(
			prefix+".state",
			prefix+".log",
			prefix+".jobs.>",
		)
		uc.Sub.Allow.Add(
			prefix+".cmd",
			prefix+".approve",
			prefix+".results.>",
		)
	case "mobile":
		uc.Pub.Allow.Add(
			prefix+".cmd",
			prefix+".approve",
		)
		uc.Sub.Allow.Add(
			prefix+".state",
			prefix+".log",
		)
	case "worker":
		uc.Pub.Allow.Add(
			prefix+".results."+env.DeviceID,
		)
		uc.Sub.Allow.Add(
			prefix+".jobs."+env.DeviceID,
			prefix+".jobs.dispatch",
		)
	default:
		return "", errors.New("unsupported_role")
	}

	return uc.Encode(s.issuerKP)
}
