;; A test against the pattern's own address always holds, but the patterns that
;; have it share a join only with each other. That decides equal-salience ties.
(deftemplate box (slot n))
(deffacts d (i 1) (i 2) (box (n 1)) (box (n 2)) (x))
(defrule plain (i ?n) (x) => (printout t "plain " ?n crlf))
(defrule own ?f <- (i ?n&~?f) (x) => (printout t "own " ?n crlf))
(defrule either ?f <- (i ?n&1|~?f) (x) => (printout t "either " ?n crlf))
(defrule own-too ?g <- (i ?n&~?g) (x) => (printout t "own-too " ?n crlf))
(defrule plain-too ?f <- (i ?n) (x) => (printout t "plain-too " ?n crlf))
(defrule box ?f <- (box (n ?n&~?f)) (x) => (printout t "box " ?n crlf))
(defrule plain-box (box (n ?n)) (x) => (printout t "plain-box " ?n crlf))
