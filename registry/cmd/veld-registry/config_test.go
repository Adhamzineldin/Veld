package main

import (
	"reflect"
	"testing"
)

func TestFirstListPrefersFlagThenEnvThenFile(t *testing.T) {
	file := []string{"https://file.example"}
	cases := []struct {
		name, flag, env string
		want            []string
	}{
		{"flag wins", "https://flag.example", "https://env.example", []string{"https://flag.example"}},
		{"env next", "", " https://a.example , ,https://b.example ", []string{"https://a.example", "https://b.example"}},
		{"file last", "", "", file},
	}
	for _, c := range cases {
		if got := firstList(c.flag, c.env, file); !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s: got %v, want %v", c.name, got, c.want)
		}
	}
}

func TestDefaultIsEmpty(t *testing.T) {
	if got := firstList("", "", nil); len(got) != 0 {
		t.Errorf("default = %v, want empty", got)
	}
}
