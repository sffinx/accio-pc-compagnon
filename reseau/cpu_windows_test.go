package reseau

import (
	"time"

	"golang.org/x/sys/windows"
)

// Temps CPU du processus (noyau + utilisateur), tous fils confondus
func tempsCPU() time.Duration {
	var creation, sortie, noyau, utilisateur windows.Filetime
	if err := windows.GetProcessTimes(windows.CurrentProcess(), &creation, &sortie, &noyau, &utilisateur); err != nil {
		return 0
	}
	cent := func(f windows.Filetime) int64 { return int64(f.HighDateTime)<<32 | int64(f.LowDateTime) }
	return time.Duration((cent(noyau) + cent(utilisateur)) * 100)
}
