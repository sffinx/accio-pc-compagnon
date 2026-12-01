//go:build !windows

package reseau

import (
	"syscall"
	"time"
)

// Temps CPU du processus (noyau + utilisateur), tous fils confondus
func tempsCPU() time.Duration {
	var u syscall.Rusage
	if err := syscall.Getrusage(syscall.RUSAGE_SELF, &u); err != nil {
		return 0
	}
	return time.Duration(u.Utime.Nano() + u.Stime.Nano())
}
