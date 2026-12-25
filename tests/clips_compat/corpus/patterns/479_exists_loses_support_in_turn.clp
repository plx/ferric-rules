; CLIPS links each partial match at an `exists` to the first fact that supports it, and at
; a `not` to the first one that blocks it. When the fact goes, it takes the last link
; first, and a link moves on to the next fact.
(defrule with-c (not (and (c ?) (exists (b ?)))) => (printout t "with c" crlf))
(defrule with-a (not (and (a ?) (exists (b ?)))) => (printout t "with a" crlf))
(defrule both (not (and (exists (b ?)) (not (b ?)))) => (printout t "both" crlf))
(defrule each (k ?x) (not (and (e ?x) (exists (f ?)))) => (printout t "each " ?x crlf))
(deffacts d (b 1) (b 2) (a 1) (c 2) (k 1) (k 2) (k 3) (f 1) (e 3) (e 1) (f 2) (e 2))
