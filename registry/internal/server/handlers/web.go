package handlers

import (
	"embed"
	"net/http"
)

//go:embed web
var webFS embed.FS

// assetTypes lists the scripts the UI page may load from /assets/. Anything
// else under /assets/ is not found. The page's CSP allows only same-origin scripts,
// so every script the UI needs is one of these embedded files.
var assetTypes = map[string]string{
	"app.js": "text/javascript; charset=utf-8",
	"qr.js":  "text/javascript; charset=utf-8",
}

// WebHandler serves the embedded single-page application.
type WebHandler struct{}

// ServeIndex serves the UI page for every path that is not an API route.
// Routing inside the page is by hash, so the server never needs to know it.
func (h *WebHandler) ServeIndex(w http.ResponseWriter, r *http.Request) {
	serveEmbedded(w, "web/index.html", "text/html; charset=utf-8", "no-cache, no-store")
}

// ServeAsset serves one of the UI's scripts, by file name.
func (h *WebHandler) ServeAsset(w http.ResponseWriter, r *http.Request) {
	name := r.PathValue("file")
	contentType, ok := assetTypes[name]
	if !ok {
		http.NotFound(w, r)
		return
	}
	serveEmbedded(w, "web/"+name, contentType, "no-cache")
}

func serveEmbedded(w http.ResponseWriter, path, contentType, cacheControl string) {
	data, err := webFS.ReadFile(path)
	if err != nil {
		http.Error(w, "not found", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Cache-Control", cacheControl)
	_, _ = w.Write(data)
}
