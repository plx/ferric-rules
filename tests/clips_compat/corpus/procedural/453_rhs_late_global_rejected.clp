;; A rule action cannot name a defglobal that the source defines after it.
;; Level: boundary
;; Covers: defrule, defglobal, source-order, compile-time-validation
(defrule r => (printout t ?*late* crlf))
(defglobal ?*late* = 3)
