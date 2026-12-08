package bridge

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"
)

const testToken = "correct-token"

func newTestTarget(t *testing.T, backend http.HandlerFunc) *url.URL {
	t.Helper()
	ts := httptest.NewServer(backend)
	t.Cleanup(ts.Close)
	u, err := url.Parse(ts.URL)
	if err != nil {
		t.Fatal(err)
	}
	return u
}

func TestRouteDenialMatrix(t *testing.T) {
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {
		t.Errorf("unrouted request %q reached the upstream", r.URL.Path)
	})
	h := NewHandler(testToken, target)

	cases := []struct {
		path string
		want int
	}{
		{"/", http.StatusNotFound},
		{"/mcp", http.StatusNotFound},
		{"/wrong/mcp", http.StatusNotFound},
		{"/" + testToken, http.StatusNotFound},
		{"/" + testToken + "/other", http.StatusNotFound},
		{"/" + testToken + "/mcp/../health", http.StatusNotFound},
		{"/" + testToken + "/mcp/%2e%2e/health", http.StatusNotFound},
		{"/" + testToken + "/mcp/%5cfoo", http.StatusNotFound},
		{"/" + strings.ToUpper(testToken) + "/health", http.StatusNotFound},
		{"/" + testToken + "/health", http.StatusNoContent},
	}

	for _, c := range cases {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "https://funnel.example"+c.path, nil))
		if rec.Code != c.want {
			t.Errorf("path %q: got status %d, want %d", c.path, rec.Code, c.want)
			continue
		}
		body := strings.ToLower(rec.Body.String())
		for _, banned := range []string{"mcp", "tailscale", "capability", testToken} {
			if strings.Contains(body, banned) {
				t.Errorf("path %q: 404 body leaks %q: %s", c.path, banned, rec.Body.String())
			}
		}
	}
}

func TestHealthMarkerHeader(t *testing.T) {
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {})
	h := NewHandler(testToken, target)

	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "https://funnel.example/"+testToken+"/health", nil))
	if got := rec.Header().Get("X-MCP-Bridge-Health"); got != "ok" {
		t.Fatalf("health marker header: got %q, want %q", got, "ok")
	}
}

func TestReverseProxyRewritesPaths(t *testing.T) {
	var seenPath, seenQuery string
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		seenPath = r.URL.Path
		seenQuery = r.URL.RawQuery
		w.Write(b)
	})
	h := NewHandler(testToken, target)

	cases := []struct{ inPath, wantPath string }{
		{"/" + testToken + "/mcp", "/mcp"},
		{"/" + testToken + "/mcp/foo", "/mcp/foo"},
	}
	for _, c := range cases {
		req := httptest.NewRequest(http.MethodPost, "https://funnel.example"+c.inPath+"?a=1", strings.NewReader("body"))
		h.ServeHTTP(httptest.NewRecorder(), req)
		if seenPath != c.wantPath || seenQuery != "a=1" {
			t.Errorf("%q: upstream saw %q?a=%s, want %q?a=1", c.inPath, seenPath, seenQuery, c.wantPath)
		}
	}
}

func TestReverseProxyPreservesLargeMCPImageResult(t *testing.T) {
	imageBase64 := strings.Repeat("A1b2", 800_000)
	body := []byte(`{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"image","data":"` + imageBase64 + `","mimeType":"image/png"},{"type":"text","text":"captured"}],"structuredContent":{"encoded_bytes":2400000}}}`)
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/mcp" {
			t.Errorf("upstream path: got %q", r.URL.Path)
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write(body)
	})
	h := NewHandler(testToken, target)
	req := httptest.NewRequest(http.MethodPost, "https://funnel.example/"+testToken+"/mcp", strings.NewReader(`{"jsonrpc":"2.0","id":7,"method":"tools/call"}`))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("unexpected HTTP status: %d", rec.Code)
	}
	if rec.Header().Get("Content-Type") != "application/json" {
		t.Fatalf("response MIME type changed: %q", rec.Header().Get("Content-Type"))
	}
	if !bytes.Equal(rec.Body.Bytes(), body) {
		t.Fatalf("MCP image payload changed in proxy: expected %d bytes, got %d", len(body), rec.Body.Len())
	}
}

func TestConcurrentAdmissionKeepsHealthAvailableAndReleasesSlot(t *testing.T) {
	started := make(chan struct{}, 1)
	release := make(chan struct{})
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("hold") == "1" {
			w.Header().Set("Content-Type", "text/event-stream")
			w.WriteHeader(http.StatusOK)
			w.(http.Flusher).Flush()
			started <- struct{}{}
			select {
			case <-release:
			case <-r.Context().Done():
			}
		}
		_, _ = io.WriteString(w, "done")
	})
	h := newHandler(testToken, target, 1)
	done := make(chan struct{})
	go func() {
		defer close(done)
		h.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest(http.MethodPost, "https://funnel.example/"+testToken+"/mcp?hold=1", nil))
	}()
	defer func() {
		close(release)
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Error("stream did not finish")
		}
	}()
	select {
	case <-started:
	case <-time.After(3 * time.Second):
		t.Fatal("upstream did not start")
	}
	for _, tc := range []struct {
		path string
		want int
	}{
		{"/" + testToken + "/mcp", http.StatusTooManyRequests},
		{"/" + testToken + "/health", http.StatusNoContent},
		{"/wrong/mcp", http.StatusNotFound},
	} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "https://funnel.example"+tc.path, nil))
		if rec.Code != tc.want {
			t.Fatalf("%s: got %d want %d", tc.path, rec.Code, tc.want)
		}
		if tc.want == 429 && rec.Header().Get("Retry-After") != "2" {
			t.Fatal("missing retry hint")
		}
	}
}

func TestAdmissionSlotReusableAfterResponse(t *testing.T) {
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) { _, _ = io.WriteString(w, "ok") })
	h := newHandler(testToken, target, 1)
	for i := 0; i < 3; i++ {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "https://funnel.example/"+testToken+"/mcp", nil))
		if rec.Code != 200 || rec.Body.String() != "ok" {
			t.Fatalf("slot leak on request %d: %d", i, rec.Code)
		}
	}
}

func TestUntrustedForwardingHeadersAreRemoved(t *testing.T) {
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) {
		for _, header := range []string{"Forwarded", "X-Forwarded-For", "X-Forwarded-Host", "X-Forwarded-Proto"} {
			if r.Header.Get(header) != "" {
				t.Errorf("untrusted %s reached upstream", header)
			}
		}
		if r.URL.EscapedPath() != "/mcp/foo" {
			t.Errorf("unexpected upstream path %q", r.URL.EscapedPath())
		}
		w.WriteHeader(http.StatusNoContent)
	})
	h := NewHandler(testToken, target)
	req := httptest.NewRequest(http.MethodPost, "https://funnel.example/"+testToken+"/mcp/%66oo", nil)
	for _, key := range []string{"Forwarded", "X-Forwarded-For", "X-Forwarded-Host", "X-Forwarded-Proto"} {
		req.Header.Set(key, "untrusted")
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusNoContent {
		t.Fatalf("status %d", rec.Code)
	}
}

func TestEmptyCapabilityFailsClosed(t *testing.T) {
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) { t.Error("empty token reached upstream") })
	h := NewHandler("", target)
	for _, path := range []string{"//mcp", "//health"} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "https://funnel.example"+path, nil))
		if rec.Code != http.StatusNotFound {
			t.Fatalf("empty token accepted: %d", rec.Code)
		}
	}
}

func TestRequestBudgetRefillsAndCapsBurst(t *testing.T) {
	now := time.Unix(100, 0)
	b := newBudget(10, 2, now)
	if !b.allow(now) || !b.allow(now) || b.allow(now) {
		t.Fatal("initial burst not enforced")
	}
	if b.allow(now.Add(99 * time.Millisecond)) {
		t.Fatal("refilled too early")
	}
	if !b.allow(now.Add(100 * time.Millisecond)) {
		t.Fatal("missing refill")
	}
	if b.allow(now.Add(-time.Second)) {
		t.Fatal("backward time minted token")
	}
	later := now.Add(time.Hour)
	if !b.allow(later) || !b.allow(later) || b.allow(later) {
		t.Fatal("idle burst cap not enforced")
	}
}

func TestRateLimitDoesNotBlockHealthOrConsumeOnInvalidRoute(t *testing.T) {
	calls := 0
	target := newTestTarget(t, func(w http.ResponseWriter, r *http.Request) { calls++; w.WriteHeader(204) })
	// No refill during this test; production has a positive refill rate.
	h := newHandlerWithBudget(testToken, target, 1, newBudget(0, 1, time.Now()))
	request := func(path string) *httptest.ResponseRecorder {
		r := httptest.NewRecorder()
		h.ServeHTTP(r, httptest.NewRequest(http.MethodPost, "https://funnel.example"+path, nil))
		return r
	}
	if request("/wrong/mcp").Code != 404 {
		t.Fatal("invalid route accepted")
	}
	if request("/"+testToken+"/mcp").Code != 204 {
		t.Fatal("first request rejected")
	}
	blocked := request("/" + testToken + "/mcp")
	if blocked.Code != 429 || blocked.Header().Get("Retry-After") != "1" {
		t.Fatal("missing rate limit")
	}
	if request("/"+testToken+"/health").Code != 204 {
		t.Fatal("health blocked by rate limit")
	}
	if calls != 1 {
		t.Fatalf("upstream calls=%d", calls)
	}
}
