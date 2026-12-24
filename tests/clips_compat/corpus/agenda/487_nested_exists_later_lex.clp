;; After another condition, the test that follows `(exists (exists P) (test))` keeps its own position.
;; Each ladder rule is named after its number of recency positions, all absent, and its specificity.
(deffacts d (u 1) (a 1) (b 1))
(defrule ladder-1-1 (exists (u ?)) => (printout t "basis1-spec1" crlf))
(defrule ladder-1-2 (exists (u 1)) => (printout t "basis1-spec2" crlf))
(defrule ladder-1-4 (exists (u 1|2|3)) => (printout t "basis1-spec4" crlf))
(defrule ladder-2-2 (exists (u ?)) (exists (u ?)) => (printout t "basis2-spec2" crlf))
(defrule ladder-2-4 (exists (u 1)) (exists (u 1)) => (printout t "basis2-spec4" crlf))
(defrule ladder-3-3 (exists (u ?)) (exists (u ?)) (exists (u ?)) => (printout t "basis3-spec3" crlf))
(defrule probe (not (missing)) (exists (exists (u ?)) (test (> 1 0))) (test (> 2 0)) => (printout t "PROBE" crlf))
