;; Rules with one first pattern share its join, whether or not a later pattern
;; joins on its address.
(deffacts d (item 1) (item 2) (held x))
(defrule r1 ?f <- (item ?n) (not (held ?f)) => (printout t "r1 " ?n crlf))
(defrule r2 (item ?n) => (printout t "r2 " ?n crlf))
(defrule r3 ?g <- (item ?n) (held ~?g) => (printout t "r3 " ?n crlf))
(defrule r4 ?f <- (item ?n) => (printout t "r4 " ?n crlf))
(defrule r5 ?f <- (item ?n) (not (held ?h&:(eq ?h ?f))) => (printout t "r5 " ?n crlf))
