; A rule starts with a negation and a test CE that fails at the reset. CLIPS does not
; look at the rule again until the next reset, also if a fact has blocked the
; negation and gone since. Behind a pattern, as in `later`, the test runs again.
(defglobal ?*open* = 0)
(defrule leading (not (stop)) (test (> ?*open* 0)) => (printout t "leading" crlf))
(defrule group (not (and (stop) (go))) (test (> ?*open* 0)) => (printout t "group" crlf))
(defrule later (go) (not (stop)) (test (> ?*open* 0)) => (printout t "later" crlf))
