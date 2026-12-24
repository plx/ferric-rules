; In what is left of the assertion, comparisons still work, but a call to a
; deffunction gives FALSE without running it.
(deffunction say (?tag) (printout t "say " ?tag crlf) TRUE)
(defrule calls (item ?x) (test (say calls)) => (printout t "calls" crlf))
(defrule compares (item ?x) (test (neq ?x c)) => (printout t "compares " ?x crlf))
(defrule negates (item ?x) (test (not (say negates))) => (printout t "negates " ?x crlf))
(defrule errs (item ?x) (test (> ?x 0)) => (printout t "errs " ?x crlf))
(defrule newer (item ?x) (test (say newer)) => (printout t "newer " ?x crlf))
