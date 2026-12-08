// Package bridge exposes exactly two capability-token-protected routes on the
// public Funnel listener. Unauthenticated paths always receive a bare 404.
package bridge

import (
	"io"
	"log"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strings"
	"sync"
	"time"
)

const MaxConcurrentMCP = 16
const MCPRequestsPerSecond = 10
const MCPRequestBurst = 40

// A single token bucket per capability/sidecar; no attacker-controlled map.
// time.Time from time.Now carries a monotonic clock reading.
type requestBudget struct {
	mu     sync.Mutex
	last   time.Time
	tokens float64
	rate   float64
	burst  float64
}

func newBudget(rate, burst float64, now time.Time) *requestBudget {
	return &requestBudget{last: now, tokens: burst, rate: rate, burst: burst}
}

func (b *requestBudget) allow(now time.Time) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	if elapsed := now.Sub(b.last).Seconds(); elapsed > 0 {
		b.tokens = min(b.burst, b.tokens+elapsed*b.rate)
		b.last = now
	}
	if b.tokens < 1 {
		return false
	}
	b.tokens--
	return true
}

// NewHandler bounds concurrent admitted MCP exchanges (including streaming
// response bodies), while keeping health independent of user workload.
func NewHandler(token string, target *url.URL) http.Handler {
	return newHandlerWithBudget(token, target, MaxConcurrentMCP, newBudget(MCPRequestsPerSecond, MCPRequestBurst, time.Now()))
}

func newHandler(token string, target *url.URL, limit int) http.Handler {
	return newHandlerWithBudget(token, target, limit, newBudget(MCPRequestsPerSecond, MCPRequestBurst, time.Now()))
}

func newHandlerWithBudget(token string, target *url.URL, limit int, budget *requestBudget) http.Handler {
	healthPath := "/" + token + "/health"
	mcpPrefix := "/" + token + "/mcp"
	slots := make(chan struct{}, limit)

	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil // loopback upstream must never use an environment proxy
	transport.MaxIdleConnsPerHost = limit
	transport.IdleConnTimeout = 90 * time.Second
	proxy := &httputil.ReverseProxy{
		Transport:     transport,
		FlushInterval: -1,
		// Standard reverse-proxy errors may include untrusted URLs/headers.
		// Expose a fixed failure response and do not print arbitrary input.
		ErrorLog: log.New(io.Discard, "", 0),
		ErrorHandler: func(w http.ResponseWriter, _ *http.Request, _ error) {
			http.Error(w, "Upstream unavailable", http.StatusBadGateway)
		},
		Rewrite: func(p *httputil.ProxyRequest) {
			p.SetURL(target)
			p.Out.URL.Path = "/mcp" + strings.TrimPrefix(p.In.URL.Path, mcpPrefix)
			p.Out.URL.RawPath = ""
			// The Rust endpoint needs no client IP or forwarding metadata.
			// Rewrite strips incoming X-Forwarded-* and Forwarded headers.
		},
	}

	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// Validate the capability before admitting any MCP exchange.
		switch {
		case token != "" && r.URL.Path == healthPath:
			w.Header().Set("X-MCP-Bridge-Health", "ok")
			w.Header().Set("Cache-Control", "no-store")
			w.WriteHeader(http.StatusNoContent)
		case token != "" && (r.URL.Path == mcpPrefix || strings.HasPrefix(r.URL.Path, mcpPrefix+"/")) && !invalidPath(r.URL.Path):
			select {
			case slots <- struct{}{}:
				defer func() { <-slots }()
				if !budget.allow(time.Now()) {
					w.Header().Set("Retry-After", "1")
					w.Header().Set("Cache-Control", "no-store")
					http.Error(w, "Request rate exceeded", http.StatusTooManyRequests)
					return
				}
				proxy.ServeHTTP(w, r)
			default:
				w.Header().Set("Retry-After", "2")
				w.Header().Set("Cache-Control", "no-store")
				http.Error(w, "Too many concurrent requests", http.StatusTooManyRequests)
			}
		default:
			http.NotFound(w, r)
		}
	})
}

// Reject traversal and ambiguous Windows-style separators before proxying.
func invalidPath(path string) bool {
	if strings.Contains(path, "\\") {
		return true
	}
	for _, part := range strings.Split(path, "/") {
		if part == "." || part == ".." {
			return true
		}
	}
	return false
}
