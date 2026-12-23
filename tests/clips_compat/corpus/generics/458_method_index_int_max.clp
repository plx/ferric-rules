;; Methods without an index still load after one with the largest index.
;; Level: boundary
;; Covers: defmethod, explicit-index, call-specific-method
(defmethod pick 2147483647 ((?x INTEGER)) integer)
(defmethod pick ((?x FLOAT)) float)
(defmethod pick ((?x SYMBOL)) symbol)
(defrule r =>
  (printout t (pick 1) " " (pick 1.0) " " (pick a) crlf)
  (printout t (call-specific-method pick 1 2.0) " " (call-specific-method pick 2 b) crlf))
