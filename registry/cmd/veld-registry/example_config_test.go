package main

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

// jsonKeys lists the config keys of t as dotted paths ("smtp.host").
func jsonKeys(t reflect.Type, prefix string) []string {
	var out []string
	for i := 0; i < t.NumField(); i++ {
		name, _, _ := strings.Cut(t.Field(i).Tag.Get("json"), ",")
		if name == "" || name == "-" {
			continue
		}
		ft := t.Field(i).Type
		if ft.Kind() == reflect.Struct {
			out = append(out, jsonKeys(ft, prefix+name+".")...)
			continue
		}
		out = append(out, prefix+name)
	}
	return out
}

// flatten turns a decoded JSON object into dotted key paths.
func flatten(m map[string]any, prefix string, into map[string]bool) {
	for k, v := range m {
		if sub, ok := v.(map[string]any); ok {
			flatten(sub, prefix+k+".", into)
			continue
		}
		into[prefix+k] = true
	}
}

// registry.config.example.json lists every key the config file can hold and
// no key the registry would ignore.
func TestExampleConfigListsEveryKeyAndOnlyThose(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("..", "..", "registry.config.example.json"))
	if err != nil {
		t.Fatal(err)
	}
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	var typed fileConfig
	if err := dec.Decode(&typed); err != nil {
		t.Fatalf("the example holds a key the registry does not read: %v", err)
	}
	var generic map[string]any
	if err := json.Unmarshal(raw, &generic); err != nil {
		t.Fatal(err)
	}
	have := map[string]bool{}
	flatten(generic, "", have)
	for _, key := range jsonKeys(reflect.TypeOf(fileConfig{}), "") {
		if !have[key] {
			t.Errorf("registry.config.example.json does not list %q", key)
		}
	}
}
