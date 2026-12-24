; A rule built over existing facts evaluates its constraints then, oldest fact
; first, and not again. A second rule takes over what the first one found.
(defglobal ?*limit* = 2)
(deffunction check (?x) (printout t "check " ?x crlf) (> ?x ?*limit*))
(deffacts d (go 1) (item 3) (item 1) (item 5))
