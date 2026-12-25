; A rule that is added over existing facts evaluates its tests fact by fact. A
; fact goes through the joins before the next one reaches a pattern.
(deffunction called (?test ?x) (printout t "[" ?test " " ?x "]") TRUE)
(defrule early (p ?x) => (printout t "early " ?x crlf))
(deffacts d (p 1) (q 1) (r 1) (p 2) (q 2) (r 2))
